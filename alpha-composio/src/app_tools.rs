//! Native app tools execute only inside a single-tool session bound by the server.
use crate::{decode, id_ok, parse, project_client, request};
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Duration;

const API: &str = "https://backend.composio.dev/api/v3.1";
pub struct NativeTools(Client);
pub struct Tool {
    pub slug: String,
    pub schema: Value,
    pub read_only: bool,
    pub no_auth: bool,
}

pub enum Outcome {
    Completed(String, String),
    Failed(String),
    Rejected(u16),
}

pub(crate) fn is_read_tool(row: &Value) -> bool {
    row["tags"].as_array().is_some_and(|tags| {
        tags.iter().any(|t| t == "readOnlyHint")
            && !tags.iter().any(|t| {
                matches!(
                    t.as_str(),
                    Some("createHint" | "updateHint" | "destructiveHint")
                )
            })
    })
}

fn tool_metadata(row: Value, app: &str, slug: &str) -> Result<Tool, String> {
    if row["slug"] != slug
        || row["toolkit"]["slug"] != app
        || row["is_deprecated"] != false
        || !row["input_parameters"].is_object()
    {
        return Err("The selected operation is no longer available for this app.".into());
    }
    let read_only = is_read_tool(&row);
    Ok(Tool {
        slug: slug.into(),
        schema: row["input_parameters"].clone(),
        read_only,
        no_auth: row["no_auth"] == true,
    })
}

fn bound_policy(subject: &str, app: &str, slug: &str, account: Option<&str>) -> Value {
    let mut p = json!({"user_id":subject,"toolkits":{"enable":[app]},"tools":{(app):{"enable":[slug]}},
        "tags":{"enable":["readOnlyHint"]},"instant":false,"manage_connections":{"enable":false,"enable_connection_removal":false},
        "search":{"enable":false},"workbench":{"enable":false,"enable_proxy_execution":false,"enable_tool_execution":false},
        "proxy_execute":{"enable":false},"execute":{"enable_multi_execute":false}});
    if let Some(id) = account {
        p["connected_accounts"] = json!({(app):id});
    }
    p
}

fn confirmed(c: &Value, subject: &str, app: &str, slug: &str, account: Option<&str>) -> bool {
    c["user_id"] == subject
        && c["toolkits"]["enabled"] == json!([app])
        && c["tools"][app]["enabled"] == json!([slug])
        && c["tags"]["enabled"] == json!(["readOnlyHint"])
        && c["instant"] == false
        && c["manage_connections"]["enabled"] == false
        && c["workbench"]["enable"] == false
        && c["proxy_execute"]["enable"] == false
        && account.is_none_or(|id| c["connected_accounts"][app] == id)
}

fn redact(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(redact),
        Value::Object(map) => {
            map.retain(|key, _| {
                let k = key.to_ascii_lowercase().replace(['-', '_'], "");
                ![
                    "password",
                    "secret",
                    "apikey",
                    "accesstoken",
                    "refreshtoken",
                    "authorization",
                    "cookie",
                    "privatekey",
                ]
                .iter()
                .any(|word| k.contains(word))
            });
            map.values_mut().for_each(redact);
        }
        _ => {}
    }
}

impl NativeTools {
    pub fn new(key: &str) -> Result<Self, String> {
        if key.is_empty() {
            return Err("The platform needs its Composio project connected.".into());
        }
        Ok(Self(project_client(key, Duration::from_secs(30))?))
    }
    pub async fn metadata(&self, app: &str, slug: &str) -> Result<Tool, String> {
        if !crate::catalog::slug_ok(app) || !id_ok(slug) {
            return Err("Invalid app operation.".into());
        }
        let row: Value = parse(
            self.0
                .get(format!("{API}/tools/{slug}?toolkit_versions=latest")),
        )
        .await?;
        tool_metadata(row, app, slug)
    }
    pub async fn session(
        &self,
        subject: &str,
        app: &str,
        tool: &Tool,
        account: Option<&str>,
    ) -> Result<String, String> {
        if !tool.read_only
            || !id_ok(subject)
            || !crate::catalog::slug_ok(app)
            || !id_ok(&tool.slug)
            || account.is_some_and(|id| !id_ok(id))
            || account.is_none() && !tool.no_auth
        {
            return Err(
                "A scoped active connection and a permitted read operation are required.".into(),
            );
        }
        let reply: Value = parse(
            self.0
                .post(format!("{API}/tool_router/session"))
                .json(&bound_policy(subject, app, &tool.slug, account)),
        )
        .await?;
        if !confirmed(&reply["config"], subject, app, &tool.slug, account) {
            return Err("Composio did not confirm the requested account and tool scope.".into());
        }
        reply["session_id"]
            .as_str()
            .filter(|s| id_ok(s))
            .map(str::to_owned)
            .ok_or("Missing scoped session.".into())
    }
    pub async fn execute(&self, sid: &str, tool: &Tool, args: &Value) -> Result<Outcome, String> {
        if !id_ok(sid) || !id_ok(&tool.slug) || !tool.read_only || !args.is_object() {
            return Err("Invalid app tool request.".into());
        }
        let res = request(
            self.0
                .post(format!("{API}/tool_router/session/{sid}/execute"))
                .json(&json!({"tool_slug":tool.slug,"arguments":args})),
        )
        .await?;
        if matches!(
            res.status().as_u16(),
            400 | 401 | 402 | 403 | 404 | 410 | 413 | 422 | 429
        ) {
            return Ok(Outcome::Rejected(res.status().as_u16()));
        }
        let mut reply: Value = decode(res).await?;
        let log = reply["log_id"]
            .as_str()
            .filter(|s| id_ok(s))
            .ok_or("Missing Composio execution receipt.")?
            .to_owned();
        if reply["result_type"] == "failed"
            || reply["data"]["successful"] == false
            || !reply["error"].is_null() && reply["error"] != "" && reply["error"] != false
        {
            return Ok(Outcome::Failed(log));
        }
        if reply["result_type"] != "completed" || reply.get("data").is_none() {
            return Err("Unconfirmed app tool outcome.".into());
        }
        redact(&mut reply["data"]);
        let content = reply["data"].to_string();
        let text = if content.chars().count() > 12000 {
            format!(
                "{} [result truncated; narrow the query]",
                content.chars().take(12000).collect::<String>()
            )
        } else {
            content
        };
        Ok(Outcome::Completed(log, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_cross_toolkit_writes_and_wrong_accounts() {
        let mut m = json!({"slug":"A_READ","toolkit":{"slug":"a"},"is_deprecated":false,"input_parameters":{"type":"object"},"tags":["readOnlyHint"]});
        assert!(tool_metadata(m.clone(), "b", "A_READ").is_err());
        m["tags"] = json!(["readOnlyHint", "updateHint"]);
        assert!(!tool_metadata(m, "a", "A_READ").unwrap().read_only);
        let c = json!({"user_id":"tenant","toolkits":{"enabled":["a"]},"tools":{"a":{"enabled":["A_READ"]}},"tags":{"enabled":["readOnlyHint"]},"instant":false,"manage_connections":{"enabled":false},"workbench":{"enable":false},"proxy_execute":{"enable":false},"connected_accounts":{"a":"ca_1"}});
        assert!(confirmed(&c, "tenant", "a", "A_READ", Some("ca_1")));
        assert!(!confirmed(&c, "other", "a", "A_READ", Some("ca_1")));
        assert!(!confirmed(&c, "tenant", "a", "A_READ", Some("ca_2")));
    }
}
