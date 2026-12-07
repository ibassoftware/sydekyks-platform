use crate::{
    App,
    error::{Error, Result},
};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
};
use rand::{RngCore, rngs::OsRng};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn cookie_name(app: &App) -> &'static str {
    if app.origin.starts_with("https://") {
        "__Host-sydekyks"
    } else {
        "sydekyks_alpha"
    }
}

fn session_cookie(app: &App, token: &str, max_age: u32) -> String {
    let secure = if app.origin.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}",
        cookie_name(app)
    )
}

pub fn hash(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| Error::unavailable("Unable to secure the alpha account."))
}

fn cookie<'a>(app: &App, headers: &'a HeaderMap) -> Option<&'a str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|item| {
            let (key, value) = item.trim().split_once('=')?;
            (key == cookie_name(app)
                && value.len() == 64
                && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then_some(value)
        })
}

pub async fn account(app: &App, headers: &HeaderMap) -> Result<Uuid> {
    let token = cookie(app, headers).ok_or_else(Error::unauthorized)?;
    sqlx::query_scalar("SELECT account FROM sessions WHERE token_hash=$1 AND expires_at>now()")
        .bind(Sha256::digest(token).to_vec())
        .fetch_optional(&app.pool)
        .await?
        .ok_or_else(Error::unauthorized)
}

pub fn same_origin(app: &App, headers: &HeaderMap) -> Result<()> {
    if headers
        .get(header::ORIGIN)
        .is_some_and(|value| value.to_str().ok() != Some(&app.origin))
    {
        return Err(Error::forbidden());
    }
    if headers
        .get("sec-fetch-site")
        .is_some_and(|value| value == "cross-site")
    {
        return Err(Error::forbidden());
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct SignIn {
    email: String,
    password: String,
}

pub async fn login(
    State(app): State<App>,
    headers: HeaderMap,
    Json(form): Json<SignIn>,
) -> Result<impl IntoResponse> {
    same_origin(&app, &headers)?;
    let email = form.email.trim().to_lowercase();
    if email.len() > 254 || form.password.len() > 256 {
        return Err(Error::unauthorized());
    }
    let permit = app.login_slots.clone().try_acquire_owned().map_err(|_| {
        Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Wait a moment and try again.".into(),
        )
    })?;
    {
        let mut attempts = app.login_attempts.lock().await;
        let now = std::time::Instant::now();
        attempts.retain(|_, (started, _)| now.duration_since(*started).as_secs() < 60);
        if attempts.len() >= 100 && !attempts.contains_key(&email) {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Wait a moment and try again.".into(),
            ));
        }
        let (_, count) = attempts.entry(email.clone()).or_insert((now, 0));
        if *count >= 8 {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Wait a moment and try again.".into(),
            ));
        }
        *count += 1;
    }
    let record: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id,password_hash FROM accounts WHERE email=$1")
            .bind(email)
            .fetch_optional(&app.pool)
            .await?;
    let encoded = record
        .as_ref()
        .map(|(_, hash)| hash.clone())
        .unwrap_or(app.dummy_hash.clone());
    let valid = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        PasswordHash::new(&encoded).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(form.password.as_bytes(), &hash)
                .is_ok()
        })
    })
    .await
    .map_err(|_| Error::unavailable("Sign-in is temporarily unavailable."))?;
    let (account, _) = record.filter(|_| valid).ok_or_else(Error::unauthorized)?;
    let mut tx = app.pool.begin().await?;
    let header = issue_session(&app, &headers, &mut tx, account).await?;
    tx.commit().await?;
    Ok(([(header::SET_COOKIE, header)], Json(json!({"signedIn":true}))))
}

pub async fn issue_session(app: &App, headers: &HeaderMap, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, account: Uuid) -> Result<String> {
    if let Some(previous) = cookie(app, headers) {
        sqlx::query("DELETE FROM sessions WHERE token_hash=$1")
            .bind(Sha256::digest(previous).to_vec())
            .execute(&mut **tx)
            .await?;
    }
    let mut random = [0; 32];
    OsRng.fill_bytes(&mut random);
    let token = hex::encode(random);
    sqlx::query("INSERT INTO sessions(token_hash,account,expires_at) VALUES ($1,$2,now()+interval '12 hours')")
        .bind(Sha256::digest(&token).to_vec()).bind(account).execute(&mut **tx).await?;
    Ok(session_cookie(app, &token, 43200))
}

pub async fn logout(State(app): State<App>, headers: HeaderMap) -> Result<impl IntoResponse> {
    same_origin(&app, &headers)?;
    if let Some(token) = cookie(&app, &headers) {
        sqlx::query("DELETE FROM sessions WHERE token_hash=$1")
            .bind(Sha256::digest(token).to_vec())
            .execute(&app.pool)
            .await?;
    }
    Ok((
        [(header::SET_COOKIE, session_cookie(&app, "", 0))],
        Json(json!({"signedIn":false})),
    ))
}

pub async fn session(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let account = account(&app, &headers).await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT w.id, w.data->>'name', m.person FROM memberships m JOIN workspaces w ON w.id=m.workspace WHERE m.account=$1 ORDER BY w.id")
        .bind(account).fetch_all(&app.pool).await?;
    let workspaces: Vec<_> = rows
        .into_iter()
        .map(|(id, name, person_id)| json!({"id":id,"name":name,"personId":person_id}))
        .collect();
    let platform_admin = crate::platform::is_admin(&app.pool, account).await?;
    Ok(Json(json!({ "workspaces": workspaces, "platformAdmin": platform_admin })))
}
