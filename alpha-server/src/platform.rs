use crate::{
    App, auth, db,
    error::{Error, Result},
    work, workspace_setup,
};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, header},
    routing::{get, post},
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::{PgPool, Postgres, Transaction, types::Json as DbJson};
use uuid::Uuid;

pub fn router() -> Router<App> {
    Router::new()
        .route("/onboarding/status", get(status))
        .route("/onboarding/email", post(request_email))
        .route("/onboarding/link", post(describe_link))
        .route("/onboarding/activate", post(activate))
        .route("/platform/workspaces", get(list).post(create_workspace))
        .route("/platform/icypeas", post(save_icypeas))
        .route("/platform/funding", post(fund))
        .route("/platform/invitation", post(renew_invite))
}

pub async fn initialize(pool: &PgPool) -> anyhow::Result<()> {
    if let Ok(raw) = std::env::var("SYDEKYKS_FOUNDER_EMAIL")
        && !raw.is_empty()
    {
        let email =
            work::email(&raw, false).map_err(|_| anyhow::anyhow!("Invalid founder address"))?;
        sqlx::query("INSERT INTO founder_setup(email,nonce,expires_at) SELECT $1,$2,now()+interval '7 days' WHERE NOT EXISTS (SELECT FROM accounts) ON CONFLICT(singleton) DO NOTHING")
            .bind(email).bind(Uuid::new_v4()).execute(pool).await?;
    }
    Ok(())
}
pub async fn is_admin(pool: &PgPool, account: Uuid) -> Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS(SELECT FROM platform_administrators WHERE account=$1)")
            .bind(account)
            .fetch_one(pool)
            .await?,
    )
}
async fn administrator(app: &App, headers: &HeaderMap) -> Result<Uuid> {
    auth::same_origin(app, headers)?;
    let actor = auth::account(app, headers).await?;
    work::allow(is_admin(&app.pool, actor).await?)?;
    Ok(actor)
}
async fn status(State(app): State<App>) -> Result<Json<Value>> {
    let available:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM founder_setup WHERE claimed_by IS NULL) AND NOT EXISTS(SELECT FROM accounts)").fetch_one(&app.pool).await?;
    Ok(Json(json!({"setupAvailable":available})))
}
fn signing_key(app: &App, nonce: Uuid) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(&app.event_key).expect("fixed key");
    mac.update(b"sydekyks browser account activation v1\0");
    mac.update(nonce.as_bytes());
    mac
}
fn invite_url(app: &App, nonce: Uuid) -> String {
    let signature = hex::encode(signing_key(app, nonce).finalize().into_bytes());
    format!("{}/activate#{nonce}.{signature}", app.origin)
}
fn invalid() -> Error {
    Error::bad(
        "This invitation has expired or has already been used. Sign in or request a new invitation.",
    )
}
fn verify(app: &App, token: &str) -> Result<Uuid> {
    if token.len() != 101 {
        return Err(invalid());
    }
    let (nonce, tag) = token.split_once('.').ok_or_else(invalid)?;
    let nonce = Uuid::parse_str(nonce).map_err(|_| invalid())?;
    signing_key(app, nonce)
        .verify_slice(&hex::decode(tag).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    Ok(nonce)
}

#[derive(Deserialize)]
struct Mail {
    host: String,
    port: u16,
    security: String,
    username: String,
    password: String,
    from: String,
}
fn mail_error() -> Error {
    Error::unavailable("We couldn't send the verification email. Please try again in a minute.")
}
fn send_verification(email: &str, link: &str) -> Result<()> {
    use lettre::{Message, SmtpTransport, Transport, transport::smtp::authentication::Credentials};
    let path = std::env::var("SYDEKYKS_SMTP_FILE").map_err(|_| mail_error())?;
    let config: Mail = crate::read_file(&path).map_err(|_| mail_error())?;
    let sender = match config.security.as_str() {
        "starttls" => SmtpTransport::starttls_relay(&config.host),
        "ssl" => SmtpTransport::relay(&config.host),
        _ => return Err(mail_error()),
    }
    .map_err(|_| mail_error())?
    .port(config.port)
    .timeout(Some(std::time::Duration::from_secs(12)))
    .credentials(Credentials::new(config.username, config.password))
    .build();
    let message=Message::builder().from(config.from.parse().map_err(|_|mail_error())?)
        .to(email.parse().map_err(|_|mail_error())?).subject("Create your Sydekyks administrator account")
        .body(format!("Open this private link to choose your password and create your own Sydekyks workspace.\n\n{link}\n\nIf you didn't request this email, you can ignore it.")).map_err(|_|mail_error())?;
    sender.send(&message).map_err(|_| mail_error())?;
    Ok(())
}
#[derive(Deserialize)]
struct Address {
    email: String,
}
async fn request_email(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Address>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let email = work::email(&input.email, false)?;
    // Re-sending keeps a previously delivered link usable until expiry or redemption.
    let nonce:Option<Uuid>=sqlx::query_scalar("UPDATE founder_setup SET last_sent=now(), nonce=CASE WHEN expires_at<=now() THEN $2 ELSE nonce END, expires_at=CASE WHEN expires_at<=now() THEN now()+interval '7 days' ELSE expires_at END WHERE email=$1 AND claimed_by IS NULL AND NOT EXISTS(SELECT FROM accounts) AND (last_sent IS NULL OR last_sent<now()-interval '1 minute') RETURNING nonce")
        .bind(&email).bind(Uuid::new_v4()).fetch_optional(&app.pool).await?;
    if let Some(nonce) = nonce {
        let link = invite_url(&app, nonce);
        tokio::task::spawn_blocking(move || send_verification(&email, &link))
            .await
            .map_err(|_| mail_error())??;
    }
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
struct Link {
    token: String,
}
async fn describe_link(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Link>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let nonce = verify(&app, &input.token)?;
    let row:Option<(String,String,Option<String>)>=sqlx::query_as("SELECT 'founder'::text,email,NULL::text FROM founder_setup WHERE nonce=$1 AND claimed_by IS NULL AND expires_at>now() AND NOT EXISTS(SELECT FROM accounts) UNION ALL SELECT 'owner',a.email,w.data->>'name' FROM owner_activations i JOIN accounts a ON a.id=i.account JOIN workspaces w ON w.id=i.workspace WHERE i.nonce=$1 AND i.expires_at>now()")
        .bind(nonce).fetch_optional(&app.pool).await?;
    let (kind, email, workspace) = row.ok_or_else(invalid)?;
    Ok(Json(
        json!({"kind":kind,"email":email,"workspace":workspace}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Activation {
    token: String,
    password: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    workspace_name: String,
    #[serde(default)]
    timezone: String,
}
fn slug(name: &str, id: Uuid) -> String {
    let base = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    let base = base
        .get(..base.len().min(35))
        .unwrap_or("")
        .trim_end_matches('-');
    format!(
        "{}-{}",
        if base.is_empty() { "workspace" } else { base },
        &id.simple().to_string()[..16]
    )
}
async fn activate(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Activation>,
) -> Result<impl axum::response::IntoResponse> {
    auth::same_origin(&app, &headers)?;
    let nonce = verify(&app, &input.token)?;
    if !(16..=256).contains(&input.password.len()) {
        return Err(Error::bad("Use a password of 16 to 256 characters."));
    }
    let mut tx = app.pool.begin().await?;
    let founder:Option<String>=sqlx::query_scalar("SELECT email FROM founder_setup WHERE nonce=$1 AND expires_at>now() AND claimed_by IS NULL FOR UPDATE").bind(nonce).fetch_optional(&mut *tx).await?;
    let (account, home) = if let Some(email) = founder {
        sqlx::query("LOCK TABLE accounts IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await?;
        let populated: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM accounts)")
            .fetch_one(&mut *tx)
            .await?;
        if populated {
            return Err(invalid());
        }
        let home = slug(&input.workspace_name, Uuid::new_v4());
        let (account, _) = workspace_setup::create_in(
            &mut tx,
            workspace_setup::Setup {
                workspace: home.clone(),
                name: input.workspace_name,
                timezone: input.timezone,
                plan: "Starter".into(),
                owner_name: input.name,
                owner_email: email,
                owner_password: Some(input.password),
            },
        )
        .await?;
        sqlx::query("INSERT INTO platform_administrators(account,home) VALUES($1,$2)")
            .bind(account)
            .bind(&home)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE founder_setup SET claimed_by=$1 WHERE singleton")
            .bind(account)
            .execute(&mut *tx)
            .await?;
        (account, home)
    } else {
        let (account,home):(Uuid,String)=sqlx::query_as("DELETE FROM owner_activations WHERE nonce=$1 AND expires_at>now() RETURNING account,workspace").bind(nonce).fetch_optional(&mut *tx).await?.ok_or_else(invalid)?;
        let hash = auth::hash(&input.password)?;
        sqlx::query("UPDATE accounts SET password_hash=$1 WHERE id=$2")
            .bind(hash)
            .bind(account)
            .execute(&mut *tx)
            .await?;
        (account, home)
    };
    let cookie = auth::issue_session(&app, &headers, &mut tx, account).await?;
    tx.commit().await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(json!({"workspace":home})),
    ))
}

async fn list(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let actor = administrator(&app, &headers).await?;
    let rows: Vec<DbJson<Value>>=sqlx::query_scalar("SELECT jsonb_build_object('id',w.id,'name',w.data->>'name','plan',w.data->>'plan','periodEnd',w.data->>'periodEnd','owner',r.terms->>'owner_email','funded',w.data->'funded','home',w.id=pa.home,'icypeasRate',(SELECT unit_microusd FROM icypeas_connections WHERE workspace=w.id),'pending',i.account IS NOT NULL) FROM workspace_setup_receipts r JOIN workspaces w ON w.id=r.workspace JOIN platform_administrators pa ON pa.account=$1 LEFT JOIN accounts a ON a.email=r.terms->>'owner_email' LEFT JOIN owner_activations i ON i.account=a.id ORDER BY (w.id=pa.home) DESC,r.created_at DESC").bind(actor).fetch_all(&app.pool).await?;
    Ok(Json(
        json!({"items":rows.into_iter().map(|r|r.0).collect::<Vec<_>>()}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewWorkspace {
    request_id: Uuid,
    name: String,
    plan: String,
    owner_name: String,
    owner_email: String,
    timezone: String,
    units: i64,
}
async fn action_tx(app: &App, actor: Uuid) -> Result<Transaction<'_, Postgres>> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT account FROM platform_administrators WHERE account=$1 FOR UPDATE")
        .bind(actor)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(Error::forbidden)?;
    Ok(tx)
}
async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    request: Uuid,
    workspace: &str,
    terms: Value,
) -> Result<()> {
    let matches:Option<bool>=sqlx::query_scalar("INSERT INTO platform_actions(actor,request_id,workspace,terms) VALUES($1,$2,$3,$4) ON CONFLICT(actor,request_id) DO UPDATE SET request_id=EXCLUDED.request_id RETURNING workspace=$3 AND terms=$4")
        .bind(actor).bind(request).bind(workspace).bind(DbJson(terms)).fetch_optional(&mut **tx).await?;
    if matches != Some(true) {
        return Err(Error::conflict(
            "That request was already saved with different details.",
        ));
    }
    Ok(())
}
async fn create_workspace(
    State(app): State<App>,
    headers: HeaderMap,
    Json(n): Json<NewWorkspace>,
) -> Result<Json<Value>> {
    let actor = administrator(&app, &headers).await?;
    if !(0..=100_000_000).contains(&n.units) {
        return Err(Error::bad("Enter a valid opening Credit amount."));
    }
    let mut tx = action_tx(&app, actor).await?;
    let id = slug(&n.name, n.request_id);
    let terms = json!({"action":"create","name":n.name,"plan":n.plan,"owner":n.owner_email,"ownerName":n.owner_name,"timezone":n.timezone,"units":n.units});
    let (account, created) = workspace_setup::create_in(
        &mut tx,
        workspace_setup::Setup {
            workspace: id.clone(),
            name: n.name,
            plan: n.plan,
            timezone: n.timezone,
            owner_name: n.owner_name,
            owner_email: n.owner_email,
            owner_password: Some(Uuid::new_v4().simple().to_string()),
        },
    )
    .await?;
    audit(&mut tx, actor, n.request_id, &id, terms).await?;
    if n.units > 0 {
        db::fund_in(
            &mut tx,
            db::Funding {
                workspace: id.clone(),
                units: n.units,
                reason: "Opening Credits approved by platform administrator".into(),
                request_id: n.request_id.to_string(),
                start_new_period: false,
            },
        )
        .await?;
    }
    if created {
        sqlx::query("INSERT INTO owner_activations(account,workspace,nonce,expires_at) VALUES($1,$2,$3,now()+interval '7 days')").bind(account).bind(&id).bind(Uuid::new_v4()).execute(&mut *tx).await?;
    }
    let nonce: Option<Uuid> = sqlx::query_scalar(
        "SELECT nonce FROM owner_activations WHERE account=$1 AND expires_at>now()",
    )
    .bind(account)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(
        json!({"workspace":id,"invitation":nonce.map(|n|invite_url(&app,n))}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    workspace: String,
    units: i64,
    reason: String,
    request_id: Uuid,
    #[serde(default)]
    start_new_period: bool,
}
async fn fund(
    State(app): State<App>,
    headers: HeaderMap,
    Json(g): Json<Grant>,
) -> Result<Json<Value>> {
    let actor = administrator(&app, &headers).await?;
    let mut tx = action_tx(&app, actor).await?;
    db::fund_in(
        &mut tx,
        db::Funding {
            workspace: g.workspace.clone(),
            units: g.units,
            reason: g.reason.clone(),
            request_id: g.request_id.to_string(),
            start_new_period: g.start_new_period,
        },
    )
    .await?;
    audit(
        &mut tx,
        actor,
        g.request_id,
        &g.workspace,
        json!({"action":"fund","units":g.units,"reason":g.reason,"newPeriod":g.start_new_period}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
struct Tenant {
    workspace: String,
}
async fn renew_invite(
    State(app): State<App>,
    headers: HeaderMap,
    Json(t): Json<Tenant>,
) -> Result<Json<Value>> {
    let actor = administrator(&app, &headers).await?;
    let mut tx = action_tx(&app, actor).await?;
    let nonce:Uuid=sqlx::query_scalar("UPDATE owner_activations i SET nonce=CASE WHEN expires_at>now() THEN nonce ELSE $1 END,workspace=$2,expires_at=CASE WHEN expires_at>now() THEN expires_at ELSE now()+interval '7 days' END FROM workspace_setup_receipts r,accounts a WHERE r.workspace=$2 AND a.email=r.terms->>'owner_email' AND i.account=a.id RETURNING i.nonce").bind(Uuid::new_v4()).bind(&t.workspace).fetch_optional(&mut *tx).await?.ok_or_else(||Error::conflict("This owner can already sign in."))?;
    audit(
        &mut tx,
        actor,
        Uuid::new_v4(),
        &t.workspace,
        json!({"action":"get-owner-invitation"}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"invitation":invite_url(&app,nonce)})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IcypeasSettings {
    workspace: String,
    api_key: Option<String>,
    unit_microusd: Option<i32>,
    #[serde(default)]
    disconnect: bool,
}
async fn save_icypeas(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<IcypeasSettings>,
) -> Result<Json<Value>> {
    let actor = administrator(&app, &headers).await?;
    let mut tx = action_tx(&app, actor).await?;
    sqlx::query("SELECT id FROM workspaces WHERE id=$1 FOR KEY SHARE")
        .bind(&input.workspace)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(Error::missing)?;
    let id = Uuid::new_v4();
    if input.disconnect {
        sqlx::query("DELETE FROM icypeas_connections WHERE workspace=$1")
            .bind(&input.workspace)
            .execute(&mut *tx)
            .await?;
    } else {
        let rate = input
            .unit_microusd
            .filter(|v| (1..=1_000_000).contains(v))
            .ok_or_else(|| Error::bad("Enter the supplier cost per 1,000 Icypeas credits."))?;
        match input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(key) => {
                if key.len() > 4096 || !key.bytes().all(|c| c.is_ascii_graphic()) {
                    return Err(Error::bad("Check the Icypeas API key."));
                }
                crate::icypeas::validate(&app, key).await?;
                let (nonce, ciphertext) = crate::provider::encrypt(
                    &app,
                    &crate::icypeas::purpose(&input.workspace),
                    key,
                )?;
                sqlx::query("INSERT INTO icypeas_connections(workspace,nonce,ciphertext,unit_microusd,revision) VALUES($1,$2,$3,$4,$5) ON CONFLICT(workspace) DO UPDATE SET nonce=$2,ciphertext=$3,unit_microusd=$4,revision=$5").bind(&input.workspace).bind(nonce).bind(ciphertext).bind(rate).bind(id).execute(&mut *tx).await?;
            }
            None => {
                let changed=sqlx::query("UPDATE icypeas_connections SET unit_microusd=$2,revision=$3 WHERE workspace=$1").bind(&input.workspace).bind(rate).bind(id).execute(&mut *tx).await?.rows_affected();
                if changed == 0 {
                    return Err(Error::bad("Enter an Icypeas API key for this workspace."));
                }
            }
        }
    }
    audit(&mut tx,actor,id,&input.workspace,json!({"action":if input.disconnect {"icypeas.disconnect"}else{"icypeas.configure"},"unitMicrousd":input.unit_microusd})).await?;
    tx.commit().await?;
    Ok(Json(json!({"connected":!input.disconnect})))
}
