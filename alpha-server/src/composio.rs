use crate::{
    App, auth, db,
    error::{Error, Result},
    model::Person,
    work,
};
use alpha_composio::{
    AppConnection,
    catalog::{AuthPlan, Catalog, slug_ok},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Default)]
pub struct PageCache(Mutex<HashMap<CatalogQuery, (Instant, Value)>>);
impl PageCache {
    fn get(&self, key: &CatalogQuery) -> Option<Value> {
        let cache = self.0.lock().ok()?;
        let (at, page) = cache.get(key)?;
        (at.elapsed() < Duration::from_secs(300)).then(|| page.clone())
    }
    fn insert(&self, key: CatalogQuery, page: Value) {
        if let Ok(mut cache) = self.0.lock() {
            cache.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(300));
            if cache.len() >= 256 {
                if let Some(key) = cache
                    .iter()
                    .min_by_key(|(_, e)| e.0)
                    .map(|(k, _)| k.clone())
                {
                    cache.remove(&key);
                }
            }
            cache.insert(key, (Instant::now(), page));
        }
    }
}
#[derive(Clone, Hash, Eq, PartialEq, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct CatalogQuery {
    kind: String,
    app: String,
    search: String,
    cursor: String,
}

async fn actor(app: &App, workspace: &str, headers: &HeaderMap) -> Result<Person> {
    let account = auth::account(app, headers).await?;
    db::membership(&app.pool, workspace, account).await?;
    let mut tx = app.pool.begin().await?;
    let (ws, _) = db::load(&mut tx, workspace, false).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    tx.commit().await?;
    Ok(actor)
}
fn catalog(app: &App) -> Result<Catalog> {
    Catalog::new(&app.config.composio_key).map_err(Error::unavailable)
}

pub async fn page(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
    Query(q): Query<CatalogQuery>,
) -> Result<Json<Value>> {
    actor(&app, &workspace, &headers).await?;
    if q.search.chars().count() > 100
        || q.cursor.len() > 1024
        || (!q.app.is_empty() && !slug_ok(&q.app))
        || !matches!(q.kind.as_str(), "apps" | "tools" | "triggers")
        || (q.kind == "apps") != q.app.is_empty()
        || (q.kind != "apps" && !q.search.is_empty())
    {
        return Err(Error::bad("Invalid catalog search."));
    }
    if q.app == crate::icypeas::APP {
        let items: Vec<_> = if q.kind == "tools" {
            crate::icypeas::OPS.iter().map(|op| op.row()).collect()
        } else {
            vec![]
        };
        return Ok(Json(json!({"items":items,"next":null})));
    }
    if q.app == crate::odoo::APP {
        if !crate::odoo::enabled(&app) {
            return Err(Error::missing());
        }
        let items: Vec<_> = if q.kind == "tools" {
            crate::odoo::Operation::ALL
                .into_iter()
                .filter(|op| op.available(&app, &workspace))
                .map(|op| op.row())
                .collect()
        } else {
            vec![]
        };
        return Ok(Json(json!({"items":items,"next":null})));
    }
    if let Some(page) = app.catalog_cache.get(&q) {
        return Ok(Json(page));
    }
    let catalog = catalog(&app)?;
    if !q.app.is_empty() {
        // Look up provenance before requesting any operation names, even for a forged slug.
        catalog.detail(&q.app).await.map_err(Error::unavailable)?;
    }
    let page = catalog
        .page(&q.kind, &q.app, q.search.trim(), &q.cursor)
        .await
        .map_err(Error::unavailable)?;
    app.catalog_cache.insert(q, page.clone());
    Ok(Json(page))
}

pub async fn connections(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let actor = actor(&app, &workspace, &headers).await?;
    let icypeas_connected = crate::icypeas::configured(&app, &workspace).await?;
    let odoo_connected = crate::odoo::configured(&app, &workspace).await?;
    let items: Vec<(String, String)> = if actor.can_connect() {
        sqlx::query_as("SELECT toolkit,status FROM composio_links WHERE workspace=$1 AND status<>'REVOKED' ORDER BY toolkit")
        .bind(&workspace).fetch_all(&app.pool).await?
    } else {
        vec![]
    };
    Ok(Json(
        json!({"icypeasConnected":icypeas_connected,"canManage":actor.can_connect(),"enabled":app.config.composio_apps_enabled,"odooAvailable":crate::odoo::enabled(&app),"odooConnected":odoo_connected,"canManageOdoo":actor.role == crate::model::Role::Owner && !actor.invited,"items":items.into_iter().map(|(slug,status)|json!({"slug":slug,"status":status})).collect::<Vec<_>>()}),
    ))
}

pub async fn update(
    State(app): State<App>,
    Path((workspace, slug, action)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    Ok(Json(
        manage_app(&app, &workspace, &slug, &action, &headers).await?,
    ))
}

async fn manage_app(
    app: &App,
    workspace: &str,
    slug: &str,
    action: &str,
    headers: &HeaderMap,
) -> Result<Value> {
    auth::same_origin(app, headers)?;
    let manager = actor(app, workspace, headers).await?;
    work::allow(manager.can_connect())?;
    if slug == crate::icypeas::APP {
        return Err(Error::bad(
            "Your platform administrator manages the Icypeas connection.",
        ));
    }
    if slug == crate::odoo::APP {
        return Err(Error::bad("Manage the iBAS 11 connection in Connections."));
    }
    if !slug_ok(slug) || !matches!(action, "link" | "status" | "revoke") {
        return Err(Error::missing());
    }
    if !app.config.composio_apps_enabled && action == "link" {
        return Err(Error::unavailable(
            "New app connections are paused by the operator.",
        ));
    }
    let catalog = catalog(app)?;
    let mut tx = app.pool.begin().await?;
    let lock = format!("{workspace}/{slug}");
    let locked: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1,0))")
            .bind(&lock)
            .fetch_one(&mut *tx)
            .await?;
    if !locked {
        return Err(Error::conflict(
            "This app connection is being updated. Refresh and try again.",
        ));
    }
    let existing:Option<(String,Option<String>,String,Option<String>,bool)>=sqlx::query_as("SELECT subject,account_id,status,config_id,auth_free FROM composio_links WHERE workspace=$1 AND toolkit=$2")
        .bind(workspace).bind(slug).fetch_optional(&mut *tx).await?;
    let override_config = app
        .config
        .composio_auth_configs
        .get(slug)
        .cloned()
        .or_else(|| {
            (slug == "gmail" && !app.config.composio_gmail_auth_config.is_empty())
                .then(|| app.config.composio_gmail_auth_config.clone())
        });
    let result = if action == "link" {
        if existing
            .as_ref()
            .is_some_and(|r| !matches!(r.2.as_str(), "REVOKED" | "EXPIRED" | "FAILED" | "INACTIVE"))
        {
            return Err(Error::conflict(
                "Check or disconnect the existing account before connecting another.",
            ));
        }
        let plan = catalog.detail(slug).await.map_err(Error::unavailable)?;
        let subject = existing
            .as_ref()
            .map(|r| r.0.clone())
            .unwrap_or_else(|| format!("sydekyks-{}", Uuid::new_v4()));
        let (config, account_id, status, redirect) = if plan == AuthPlan::NoAuth {
            (None, None, "ACTIVE", None)
        } else {
            let config = if let Some(config) =
                override_config.or_else(|| existing.as_ref().and_then(|r| r.3.clone()))
            {
                config
            } else {
                if plan == AuthPlan::SetupRequired {
                    return Err(Error::conflict(
                        "Setup required. This provider needs an operator-configured authentication method before you can connect.",
                    ));
                }
                let scope = hex::encode(Sha256::digest(lock.as_bytes()));
                catalog
                    .config(slug, &format!("Sydekyks-{}", &scope[..24]), &plan)
                    .await
                    .map_err(Error::unavailable)?
            };
            let client = AppConnection::new(&app.config.composio_key, slug, &config)
                .map_err(Error::unavailable)?;
            let link = client.link(&subject).await.map_err(Error::unavailable)?;
            (
                Some(config),
                Some(link.account_id),
                "INITIATED",
                Some(link.redirect_url),
            )
        };
        sqlx::query("INSERT INTO composio_links(workspace,toolkit,subject,config_id,account_id,status,auth_free) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(workspace,toolkit) DO UPDATE SET config_id=excluded.config_id,account_id=excluded.account_id,status=excluded.status,auth_free=excluded.auth_free,changed_at=now()")
            .bind(workspace).bind(slug).bind(subject).bind(config).bind(account_id).bind(status).bind(plan==AuthPlan::NoAuth).execute(&mut *tx).await?;
        let protected = redirect
            .as_deref()
            .map(|url| {
                crate::provider::encrypt(app, &format!("app-link/{lock}/{}", manager.id), url)
            })
            .transpose()?;
        let (nonce, ciphertext) = protected.unzip();
        sqlx::query("UPDATE composio_links SET link_actor=$3,link_nonce=$4,link_ciphertext=$5,link_created_at=now() WHERE workspace=$1 AND toolkit=$2")
            .bind(workspace).bind(slug).bind(&manager.id).bind(nonce).bind(ciphertext).execute(&mut *tx).await?;
        json!({"status":status,"redirectUrl":redirect})
    } else {
        let (subject, account_id, status, config, auth_free) =
            existing.ok_or_else(Error::missing)?;
        let status = if status == "REVOKED" || auth_free && action == "revoke" {
            "REVOKED".into()
        } else if auth_free {
            status
        } else {
            let config = config.or(override_config).ok_or_else(|| {
                Error::unavailable(
                    "Restore the original authentication configuration to manage this account.",
                )
            })?;
            let client = AppConnection::new(&app.config.composio_key, slug, &config)
                .map_err(Error::unavailable)?;
            let id = account_id.ok_or_else(Error::missing)?;
            if action == "revoke" {
                client
                    .revoke(&subject, &id)
                    .await
                    .map_err(Error::unavailable)?;
                "REVOKED".into()
            } else {
                client
                    .status(&subject, &id)
                    .await
                    .map_err(Error::unavailable)?
            }
        };
        sqlx::query("UPDATE composio_links SET status=$3,changed_at=now() WHERE workspace=$1 AND toolkit=$2").bind(workspace).bind(slug).bind(&status).execute(&mut *tx).await?;
        let pending = matches!(
            status.as_str(),
            "INITIATED" | "INITIALIZING" | "INITIATING" | "PENDING"
        );
        let resume: Option<(Vec<u8>, Vec<u8>)> = if pending {
            sqlx::query_as("SELECT link_nonce,link_ciphertext FROM composio_links WHERE workspace=$1 AND toolkit=$2 AND link_actor=$3 AND link_ciphertext IS NOT NULL AND link_created_at > now()-interval '1 hour'")
                .bind(workspace).bind(slug).bind(&manager.id).fetch_optional(&mut *tx).await?
        } else {
            sqlx::query("UPDATE composio_links SET link_actor=NULL,link_nonce=NULL,link_ciphertext=NULL,link_created_at=NULL WHERE workspace=$1 AND toolkit=$2")
                .bind(workspace).bind(slug).execute(&mut *tx).await?;
            None
        };
        let redirect = resume
            .map(|(nonce, data)| {
                crate::provider::decrypt(
                    app,
                    &format!("app-link/{lock}/{}", manager.id),
                    &nonce,
                    &data,
                )
            })
            .transpose()?;
        json!({"status":status,"redirectUrl":redirect})
    };
    tx.commit().await?;
    Ok(result)
}

// Previous clients address their single Gmail account through this route.
pub async fn manage(
    State(app): State<App>,
    Path((workspace, action)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let result = manage_app(&app, &workspace, "gmail", &action, &headers).await?;
    let view = work::view(State(app), Path(workspace), headers).await?;
    Ok(Json(json!({"result":result,"view":view.0})))
}
