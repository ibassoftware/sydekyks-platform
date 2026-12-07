use crate::{
    auth,
    error::{Error, Result},
    model::{Charge, Person, Provider, Role, Workspace, id},
    work,
};
use chrono::{Months, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction, types::Json};
use uuid::Uuid;

#[derive(Deserialize)]
pub struct Setup {
    pub workspace: String,
    pub name: String,
    pub plan: String,
    pub timezone: String,
    pub owner_name: String,
    pub owner_email: String,
    #[serde(default)]
    pub owner_password: Option<String>,
}

pub async fn create(pool: &PgPool, request: Setup) -> Result<()> {
    let mut tx = pool.begin().await?;
    create_in(&mut tx, request).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn create_in(tx: &mut Transaction<'_, Postgres>, request: Setup) -> Result<(Uuid, bool)> {
    let slug = request.workspace.trim();
    if slug.is_empty()
        || slug.len() > 64
        || slug.starts_with('-')
        || slug.ends_with('-')
        || !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(Error::bad(
            "Use a workspace ID of up to 64 lowercase letters, numbers or hyphens.",
        ));
    }
    if !matches!(request.plan.as_str(), "Starter" | "Growth" | "Scale")
        || request.timezone.parse::<chrono_tz::Tz>().is_err()
    {
        return Err(Error::bad(
            "Choose Starter, Growth or Scale and a valid IANA time zone.",
        ));
    }
    let name = work::limited(&request.name, 100, false)?;
    let owner_name = work::limited(&request.owner_name, 100, false)?;
    let email = work::email(&request.owner_email, false)?;
    let terms = json!({"name":name,"plan":request.plan,"zone":request.timezone,"owner_name":owner_name,"owner_email":email});
    let person = Person {
        id: id(),
        name: owner_name,
        email: email.clone(),
        role: Role::Owner,
        color: "violet".into(),
        invited: false,
    };
    let start = Utc::now();
    let workspace = Workspace {
        id: slug.into(),
        name,
        workspace_email: email.clone(),
        timezone: request.timezone,
        people: vec![person.clone()],
        agent_list: vec![],
        sources: vec![],
        connections: vec![],
        approvals: vec![],
        runs: vec![],
        chats: Default::default(),
        chat_sessions: Default::default(),
        provider_default: Provider::Managed,
        provider_links: Default::default(),
        notifications: Default::default(),
        plan: request.plan,
        funded: 0,
        opening_charges: Charge::default(),
        period_start: start.to_rfc3339(),
        period_end: (start + Months::new(1)).to_rfc3339(),
        billing_requests: vec![],
        suppression: vec![],
        managed_mode: String::new(),
        open_ai_mode: None,
        composio_available: false,
        composio_status: None,
    };
    let inserted =
        sqlx::query("INSERT INTO workspaces(id,data) VALUES($1,$2) ON CONFLICT(id) DO NOTHING")
            .bind(slug)
            .bind(Json(workspace))
            .execute(&mut **tx)
            .await?;
    if inserted.rows_affected() == 0 {
        let saved: Option<Json<Value>> =
            sqlx::query_scalar("SELECT terms FROM workspace_setup_receipts WHERE workspace=$1")
                .bind(slug)
                .fetch_optional(&mut **tx)
                .await?;
        if !saved.is_some_and(|saved| saved.0 == terms) {
            return Err(Error::conflict(
                "The workspace ID already belongs to another installation or setup request.",
            ));
        }
        let owner = sqlx::query_scalar("SELECT id FROM accounts WHERE email=$1").bind(&email).fetch_one(&mut **tx).await?;
        return Ok((owner, false));
    }
    let existing: Option<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE email=$1")
        .bind(&email)
        .fetch_optional(&mut **tx)
        .await?;
    let (account, created) = if let Some(account) = existing {
        (account, false)
    } else {
        let password = request.owner_password.as_deref().unwrap_or("");
        if !(16..=256).contains(&password.len()) {
            return Err(Error::bad(
                "A new owner needs a password of 16 to 256 characters.",
            ));
        }
        let hashed = auth::hash(password)?;
        let candidate = Uuid::new_v4();
        let saved = sqlx::query_scalar(
            "INSERT INTO accounts(id,email,password_hash) VALUES($1,$2,$3)
            ON CONFLICT(email) DO UPDATE SET email=EXCLUDED.email RETURNING id",
        )
        .bind(candidate)
        .bind(&email)
        .bind(hashed)
        .fetch_one(&mut **tx)
        .await?;
        (saved, saved == candidate)
    };
    sqlx::query("INSERT INTO memberships(workspace,account,person) VALUES($1,$2,$3)")
        .bind(slug)
        .bind(account)
        .bind(person.id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO workspace_setup_receipts(workspace,terms) VALUES($1,$2)")
        .bind(slug)
        .bind(Json(terms))
        .execute(&mut **tx)
        .await?;
    Ok((account, created))
}
