//! Hosted analysis sessions and workspace-bound app connections through Composio.
pub mod analysis;
pub mod app_tools;
pub mod catalog;
use reqwest::{
    Client, RequestBuilder, StatusCode, Url,
    header::{HeaderMap, HeaderValue},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::time::Duration;

const API: &str = "https://backend.composio.dev/api/v3";
const MAX_REPLY: usize = 1024 * 1024;

pub struct AppConnection {
    toolkit: String,
    client: Client,
    config: String,
}

pub struct Link {
    pub account_id: String,
    pub redirect_url: String,
}

#[derive(Deserialize)]
struct RemoteLink {
    connected_account_id: String,
    redirect_url: String,
}

#[derive(Deserialize)]
struct Toolkit {
    slug: String,
}
#[derive(Deserialize)]
struct Config {
    id: String,
    #[serde(default)]
    is_disabled: bool,
}
#[derive(Deserialize)]
struct Account {
    id: String,
    user_id: String,
    toolkit: Toolkit,
    auth_config: Config,
    status: String,
    #[serde(default)]
    is_disabled: bool,
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}
fn actor_ok(user: &str) -> bool {
    !user.is_empty() && user.len() <= 256 && !user.chars().any(char::is_control)
}
fn account_path(id: &str) -> Result<String, String> {
    if !id_ok(id) {
        return Err("Invalid app connection ID.".into());
    }
    Ok(format!("{API}/connected_accounts/{id}"))
}
fn checked_link(value: RemoteLink) -> Result<Link, String> {
    let url = Url::parse(&value.redirect_url).map_err(|_| "Invalid consent URL.")?;
    if !id_ok(&value.connected_account_id)
        || url.scheme() != "https"
        || url.host_str() != Some("connect.composio.dev")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Err("Composio did not return a supported consent link.".into());
    }
    Ok(Link {
        account_id: value.connected_account_id,
        redirect_url: value.redirect_url,
    })
}
fn checked_status(
    a: Account,
    user: &str,
    id: &str,
    config: &str,
    toolkit: &str,
) -> Result<String, String> {
    if a.id != id
        || a.user_id != user
        || !a.toolkit.slug.eq_ignore_ascii_case(toolkit)
        || a.auth_config.id != config
    {
        return Err("The app connection does not match the saved workspace binding.".into());
    }
    if a.is_disabled || a.auth_config.is_disabled {
        return Ok("DISABLED".into());
    }
    Ok(match a.status.as_str() {
        "ACTIVE" | "INITIATING" | "INITIALIZING" | "INITIATED" | "PENDING" | "EXPIRED"
        | "FAILED" | "INACTIVE" | "REVOKED" => a.status,
        _ => "UNKNOWN".into(),
    })
}
async fn request(builder: RequestBuilder) -> Result<reqwest::Response, String> {
    builder
        .send()
        .await
        .map_err(|_| "Composio could not be reached.".into())
}
async fn decode<T: DeserializeOwned>(mut res: reqwest::Response) -> Result<T, String> {
    if !res.status().is_success() {
        return Err(format!("Composio returned HTTP {}.", res.status().as_u16()));
    }
    let mut data = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|_| "Composio's response was interrupted.")?
    {
        if chunk.len() > MAX_REPLY - data.len() {
            return Err("Composio's response was too large.".into());
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| "Composio returned an unreadable response.".into())
}
async fn parse<T: DeserializeOwned>(builder: RequestBuilder) -> Result<T, String> {
    decode(request(builder).await?).await
}
fn project_client(key: &str, timeout: Duration) -> Result<Client, String> {
    let mut header = HeaderValue::from_str(key).map_err(|_| "Invalid Composio credential.")?;
    header.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert("x-api-key", header);
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(timeout)
        .default_headers(headers)
        .build()
        .map_err(|_| "The Composio client could not start.")?;
    Ok(client)
}
impl AppConnection {
    pub fn new(key: &str, toolkit: &str, auth_config_id: &str) -> Result<Self, String> {
        if key.trim().is_empty() || !id_ok(toolkit) || !id_ok(auth_config_id) {
            return Err("Configure the Composio project and app authentication first.".into());
        }
        let client = project_client(key, Duration::from_secs(20))?;
        Ok(Self {
            client,
            toolkit: toolkit.into(),
            config: auth_config_id.to_owned(),
        })
    }
    pub async fn managed_auth(&self) -> Result<bool, String> {
        let v: serde_json::Value = parse(
            self.client
                .get(format!("{API}/auth_configs/{}", self.config)),
        )
        .await?;
        if v["id"] != self.config || v["toolkit"]["slug"] != self.toolkit {
            return Err("Unverified app authentication configuration.".into());
        }
        v["is_composio_managed"]
            .as_bool()
            .ok_or("Missing app pricing classification.".into())
    }
    pub async fn link(&self, user_id: &str) -> Result<Link, String> {
        if !actor_ok(user_id) {
            return Err("Missing workspace connection owner.".into());
        }
        let data = json!({"auth_config_id":self.config, "user_id":user_id});
        checked_link(
            parse(
                self.client
                    .post(format!("{API}/connected_accounts/link"))
                    .json(&data),
            )
            .await?,
        )
    }
    async fn lookup(&self, user_id: &str, account_id: &str) -> Result<Option<String>, String> {
        let res = request(
            self.client
                .get(account_path(account_id)?)
                .timeout(Duration::from_secs(8)),
        )
        .await
        .map_err(|_| "Connection status is temporarily unavailable. Try Check status again.")?;
        if res.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let account: Account = decode(res).await?;
        checked_status(account, user_id, account_id, &self.config, &self.toolkit).map(Some)
    }
    pub async fn status(&self, user_id: &str, account_id: &str) -> Result<String, String> {
        Ok(self
            .lookup(user_id, account_id)
            .await?
            .unwrap_or_else(|| "REVOKED".into()))
    }
    pub async fn revoke(&self, user_id: &str, account_id: &str) -> Result<(), String> {
        let path = account_path(account_id)?;
        // A repeated revoke after a lost response should converge on the same local state.
        if self.lookup(user_id, account_id).await?.is_none() {
            return Ok(());
        }
        let res = self
            .client
            .delete(path)
            .send()
            .await
            .map_err(|_| "Could not confirm disconnection.")?;
        if res.status().is_success() || res.status() == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(format!("Composio returned HTTP {}.", res.status().as_u16()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_a_bound_gmail_account() {
        let data = json!({"id":"ca_1","user_id":"workspace-1-person-1","toolkit":{"slug":"gmail"},"auth_config":{"id":"ac_a"},"status":"ACTIVE"});
        let account = || serde_json::from_value(data.clone()).unwrap();
        assert_eq!(
            checked_status(account(), "workspace-1-person-1", "ca_1", "ac_a", "gmail").unwrap(),
            "ACTIVE"
        );
        assert!(
            checked_status(account(), "workspace-1-person-1", "ca_1", "ac_a", "outlook").is_err()
        );
        assert!(
            checked_status(account(), "workspace-2-person-1", "ca_1", "ac_a", "gmail").is_err()
        );
        assert!(
            checked_status(account(), "workspace-1-person-1", "ca_2", "ac_a", "gmail").is_err()
        );
        assert!(
            checked_status(account(), "workspace-1-person-1", "ca_1", "ac_b", "gmail").is_err()
        );
    }
    #[test]
    fn only_returns_a_hosted_consent_link() {
        let link = |url: &str| {
            checked_link(RemoteLink {
                connected_account_id: "ca_1".into(),
                redirect_url: url.into(),
            })
        };
        assert!(link("https://connect.composio.dev/link/ln_x").is_ok());
        assert!(link("http://connect.composio.dev/").is_err());
        assert!(link("https://connect.composio.dev.example/").is_err());
    }
    #[test]
    fn disabled_grants_cannot_be_active() {
        let account = serde_json::from_value(json!({"id":"ca_1","user_id":"owner","toolkit":{"slug":"gmail"},"auth_config":{"id":"ac_1","is_disabled":true},"status":"ACTIVE"})).unwrap();
        assert_eq!(
            checked_status(account, "owner", "ca_1", "ac_1", "gmail").unwrap(),
            "DISABLED"
        );
    }
}
