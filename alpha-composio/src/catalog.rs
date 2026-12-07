//! Only public native catalog metadata may leave this adapter.
use crate::{id_ok, parse, project_client};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::time::Duration;

const API: &str = "https://backend.composio.dev/api/v3.1";
pub struct Catalog(Client);

#[derive(Debug, PartialEq)]
pub enum AuthPlan {
    Managed,
    UserCredential(String),
    NoAuth,
    SetupRequired,
}

fn public_app(row: &Value) -> bool {
    row["type"] == "native" && row["is_local_toolkit"] == false && row["deprecated"] != true
}
fn logo(value: &Value) -> Option<&str> {
    let source = value.as_str()?;
    let url = Url::parse(source).ok()?;
    (url.origin().ascii_serialization() == "https://logos.composio.dev"
        && url.username().is_empty()
        && url.password().is_none()
        && url.path().starts_with("/api/")
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(source)
}
fn label(value: &Value, limit: usize) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(limit)
        .collect()
}
pub fn slug_ok(slug: &str) -> bool {
    id_ok(slug) && slug.len() <= 100 && slug == slug.to_ascii_lowercase()
}

fn auth_plan(detail: &Value) -> AuthPlan {
    if detail["composio_managed_auth_schemes"]
        .as_array()
        .is_some_and(|s| !s.is_empty())
    {
        return AuthPlan::Managed;
    }
    for scheme in detail["auth_config_details"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let mode = scheme["mode"].as_str().unwrap_or("");
        if mode == "NO_AUTH" {
            return AuthPlan::NoAuth;
        }
        if matches!(
            mode,
            "API_KEY" | "BEARER_TOKEN" | "BASIC" | "BASIC_WITH_JWT"
        ) && scheme
            .pointer("/fields/auth_config_creation/required")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            return AuthPlan::UserCredential(mode.into());
        }
    }
    AuthPlan::SetupRequired
}
impl Catalog {
    pub fn new(key: &str) -> Result<Self, String> {
        if key.trim().is_empty() {
            return Err("App catalog needs a configured Composio project.".into());
        }
        Ok(Self(project_client(key, Duration::from_secs(15))?))
    }
    pub async fn detail(&self, slug: &str) -> Result<AuthPlan, String> {
        if !slug_ok(slug) {
            return Err("Invalid app.".into());
        }
        let row: Value = parse(self.0.get(format!("{API}/toolkits/{slug}"))).await?;
        if !public_app(&row) || row["slug"] != slug {
            return Err("This app is unavailable in the public catalog.".into());
        }
        Ok(auth_plan(&row))
    }
    pub async fn page(
        &self,
        kind: &str,
        slug: &str,
        search: &str,
        cursor: &str,
    ) -> Result<Value, String> {
        let mut params = vec![("limit", "8")];
        if !cursor.is_empty() {
            params.push(("cursor", cursor));
        }
        let path = match kind {
            "apps" => {
                params.extend([("type", "native"), ("include_deprecated", "false")]);
                if !search.is_empty() {
                    params.push(("search", search));
                }
                "toolkits"
            }
            "tools" if slug_ok(slug) => {
                params.extend([
                    ("toolkit_slug", slug),
                    ("toolkit_versions", "latest"),
                    ("include_deprecated", "false"),
                ]);
                if !search.is_empty() {
                    params.push(("search", search));
                }
                "tools"
            }
            "triggers" if slug_ok(slug) => {
                params.extend([("toolkit_slugs", slug), ("toolkit_versions", "latest")]);
                "triggers_types"
            }
            _ => return Err("Choose an app and a catalog section.".into()),
        };
        let page: Value = parse(
            self.0.get(
                Url::parse_with_params(&format!("{API}/{path}"), &params)
                    .map_err(|_| "Invalid catalog query.")?,
            ),
        )
        .await?;
        let mut items = Vec::new();
        for row in page["items"]
            .as_array()
            .ok_or("Composio returned an invalid catalog page.")?
        {
            let id = row["slug"].as_str().unwrap_or_default();
            if !id_ok(id) {
                continue;
            }
            if kind == "apps" {
                if !public_app(row) || !slug_ok(id) {
                    continue;
                }
                items.push(json!({"slug":id,"name":label(&row["name"],120),"description":label(&row["meta"]["description"],300),
                    "logo":logo(&row["meta"]["logo"]), "tools":row["meta"]["tools_count"].as_u64(),"triggers":row["meta"]["triggers_count"].as_u64(),
                    "auth":row["auth_schemes"].as_array().into_iter().flatten().filter_map(Value::as_str).take(8).collect::<Vec<_>>() }));
            } else if row["toolkit"]["slug"] == slug && row["is_deprecated"] != true {
                items.push(json!({"slug":id,"name":label(&row["name"],150),"description":label(&row["description"],300),"delivery":label(&row["type"],30),"readOnly":crate::app_tools::is_read_tool(row)}));
            }
        }
        Ok(
            json!({"items":items,"next":page["next_cursor"].as_str().filter(|s| !s.is_empty() && s.len()<=1024)}),
        )
    }
    pub async fn config(&self, slug: &str, name: &str, plan: &AuthPlan) -> Result<String, String> {
        // Reconcile a prior creation whose response or local transaction was lost.
        let list: Value = parse(
            self.0.get(
                Url::parse_with_params(
                    &format!("{API}/auth_configs"),
                    [("toolkit_slug", slug), ("search", name)],
                )
                .map_err(|_| "Invalid config lookup.")?,
            ),
        )
        .await?;
        let (kind, scheme) = match plan {
            AuthPlan::Managed => ("use_composio_managed_auth", None),
            AuthPlan::UserCredential(v) => ("use_custom_auth", Some(v.as_str())),
            _ => return Err("This app needs its own authentication configuration.".into()),
        };
        if let Some(row) = list["items"]
            .as_array()
            .ok_or("Invalid authentication configuration list.")?
            .iter()
            .find(|r| {
                r["toolkit"]["slug"] == slug
                    && r["name"] == name
                    && r["status"] == "ENABLED"
                    && r["is_composio_managed"].as_bool() == Some(scheme.is_none())
                    && scheme.is_none_or(|s| r["auth_scheme"] == s)
            })
        {
            return row["id"]
                .as_str()
                .filter(|id| id_ok(id))
                .map(str::to_owned)
                .ok_or_else(|| "Invalid authentication configuration.".into());
        }
        let mut config = json!({"type":kind,"name":name,"credentials":{}});
        if let Some(s) = scheme {
            // The REST create request uses camelCase here. Responses use auth_scheme.
            config["authScheme"] = json!(s);
        }
        let result: Value = parse(
            self.0
                .post(format!("{API}/auth_configs"))
                .json(&json!({"toolkit":{"slug":slug},"auth_config":config})),
        )
        .await?;
        if result["toolkit"]["slug"] != slug {
            return Err("The authentication configuration belongs to another app.".into());
        }
        result["auth_config"]["id"]
            .as_str()
            .filter(|id| id_ok(id))
            .map(str::to_owned)
            .ok_or_else(|| "Invalid authentication configuration.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chooses_from_metadata() {
        let details = |mode: &str, required: Value| json!({"auth_config_details":[{"mode":mode,"fields":{"auth_config_creation":{"required":required}}}]});
        assert_eq!(
            auth_plan(&details("API_KEY", json!([]))),
            AuthPlan::UserCredential("API_KEY".into())
        );
        assert_eq!(
            auth_plan(&details("API_KEY", json!(["instance"]))),
            AuthPlan::SetupRequired
        );
        assert_eq!(auth_plan(&details("NO_AUTH", json!([]))), AuthPlan::NoAuth);
        assert_eq!(
            auth_plan(&details("OAUTH2", json!([]))),
            AuthPlan::SetupRequired
        );
        assert_eq!(
            auth_plan(&json!({"composio_managed_auth_schemes":["OAUTH2"]})),
            AuthPlan::Managed
        );
        assert!(!public_app(
            &json!({"type":"custom","is_local_toolkit":false})
        ));
    }
}
