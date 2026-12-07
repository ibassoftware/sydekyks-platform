//! A tool can prepare lead data, while only the requester's authenticated confirmation can write to iBAS.
use super::*;
use crate::model::{Agent, Workspace};
use sha2::{Digest, Sha256};
use sqlx::types::Json as DbJson;
use std::collections::HashSet;

pub const TOOL: &str = "prepare_leads";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Lead {
    company: String,
    title: String,
    fit: String,
    contact: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    leads: Vec<Lead>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    company: String,
    record_id: i64,
    url: String,
    existing: bool,
}

#[derive(sqlx::FromRow)]
struct StateRow {
    revision: Uuid,
    leads: DbJson<Vec<Lead>>,
    receipts: DbJson<Vec<Receipt>>,
    status: String,
    confirmed_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub fn schema() -> Value {
    json!({
        "type":"object","properties":{
            "leads":{"type":"array","minItems":1,"maxItems":5,"items":{
                "type":"object","properties":{
                    "company":{"type":"string","maxLength":160},"title":{"type":"string","maxLength":200},
                    "fit":{"type":"string","maxLength":600},"contact":{"type":"string","maxLength":160},
                    "email":{"type":"string","maxLength":254}
                },"required":["company","title","fit"],"additionalProperties":false
            }}
        },"required":["leads"],"additionalProperties":false
    })
}

pub(super) fn bounded_text(value: &str, max: usize) -> Result<String> {
    let value = work::limited(value, max, false)?;
    if value.chars().any(char::is_control) {
        return Err(Error::bad("Supply plain text for the record details."));
    }
    Ok(value)
}

fn clean_proposal(args: &Value) -> Result<Vec<Lead>> {
    let mut proposal: Proposal = parse(args)?;
    if !(1..=5).contains(&proposal.leads.len()) {
        return Err(Error::bad("Select between one and five leads."));
    }
    let mut companies = HashSet::new();
    for lead in &mut proposal.leads {
        lead.company = bounded_text(&lead.company, 160)?;
        lead.title = bounded_text(&lead.title, 200)?;
        lead.fit = bounded_text(&lead.fit, 600)?;
        lead.contact = lead
            .contact
            .as_deref()
            .map(|value| bounded_text(value, 160))
            .transpose()?;
        lead.email = lead
            .email
            .as_deref()
            .map(|value| work::email(value, false))
            .transpose()?;
        if !companies.insert(lead.company.to_lowercase()) {
            return Err(Error::bad("Select only one lead per company."));
        }
    }
    Ok(proposal.leads)
}

fn granted(agent: &Agent, slug: &str) -> bool {
    agent
        .live_app_reads
        .iter()
        .any(|grant| grant.strip_prefix("odoo11/") == Some(slug))
        && agent
            .current()
            .catalog_selections
            .iter()
            .any(|tool| tool.kind == "tools" && tool.toolkit == APP && tool.slug == slug)
}

pub async fn prepare(
    tx: &mut Transaction<'_, Postgres>,
    ws: &Workspace,
    run_index: usize,
    account: Uuid,
    revision: Uuid,
    args: &Value,
) -> Result<String> {
    let run = &ws.runs[run_index];
    work::allow(run.kind == "Chat" && !run.shared)?;
    let leads = clean_proposal(args)?;
    let changed = sqlx::query("INSERT INTO odoo_lead_actions(workspace,run_id,requested_by,revision,leads) VALUES($1,$2,$3,$4,$5) ON CONFLICT(workspace,run_id) DO NOTHING")
        .bind(&ws.id).bind(&run.id).bind(account).bind(revision).bind(DbJson(&leads)).execute(&mut **tx).await?.rows_affected();
    if changed == 0 {
        return Err(Error::conflict(
            "This reply already has a lead confirmation. Ask the user to review its card.",
        ));
    }
    Ok(format!(
        "Prepared {} leads for the requester's confirmation in this chat. The cards beneath the response let the requester review and save them in iBAS. Nothing has been saved yet.",
        leads.len()
    ))
}

pub fn router() -> Router<App> {
    Router::new()
        .route("/workspaces/{workspace}/odoo-leads/{run_id}", get(details))
        .route(
            "/workspaces/{workspace}/odoo-leads/{run_id}/confirm",
            post(confirm),
        )
}

pub(super) async fn session_account(
    app: &App,
    workspace: &str,
    headers: &HeaderMap,
) -> Result<Uuid> {
    if !enabled(app) {
        return Err(Error::missing());
    }
    let account = auth::account(app, headers).await?;
    db::membership(&app.pool, workspace, account).await?;
    Ok(account)
}

pub(super) async fn check_actor(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    run_id: &str,
    account: Uuid,
    confirmation_tool: Option<&str>,
) -> Result<()> {
    let (ws, _) = db::load(tx, workspace, confirmation_tool.is_some()).await?;
    let actor = db::actor(tx, &ws, account).await?;
    let run = ws
        .runs
        .iter()
        .find(|run| {
            run.id == run_id
                && run.by == actor.id
                && run.kind == "Chat"
                && !run.shared
                && run.status == "Completed"
        })
        .ok_or_else(Error::missing)?;
    let agent = ws.agent(&run.agent_id).ok_or_else(Error::missing)?;
    work::allow(!actor.invited && agent.can_chat(&actor))?;
    if confirmation_tool.is_some_and(|tool| {
        agent.state != "Active" || agent.current_version != run.version || !granted(agent, tool)
    }) {
        return Err(Error::conflict(
            "The agent's published access changed. Prepare the iBAS action again.",
        ));
    }
    Ok(())
}

async fn row(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    run_id: &str,
    account: Uuid,
) -> Result<StateRow> {
    sqlx::query_as("SELECT revision,leads,receipts,status,confirmed_at FROM odoo_lead_actions WHERE workspace=$1 AND run_id=$2 AND requested_by=$3 FOR UPDATE")
        .bind(workspace).bind(run_id).bind(account).fetch_optional(&mut **tx).await?
        .ok_or_else(Error::missing)
}

fn payload(row: &StateRow) -> Value {
    let status = if row.status == "processing"
        && row
            .confirmed_at
            .is_some_and(|at| chrono::Utc::now() - at > chrono::Duration::minutes(3))
    {
        "incomplete"
    } else {
        &row.status
    };
    json!({"status":status,"leads":row.leads.0,"receipts":row.receipts.0})
}

async fn details(
    State(app): State<App>,
    Path((workspace, run_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let account = session_account(&app, &workspace, &headers).await?;
    let mut tx = app.pool.begin().await?;
    check_actor(&mut tx, &workspace, &run_id, account, None).await?;
    let proposal = row(&mut tx, &workspace, &run_id, account).await?;
    tx.commit().await?;
    Ok(Json(payload(&proposal)))
}

async fn confirm(
    State(app): State<App>,
    Path((workspace, run_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = session_account(&app, &workspace, &headers).await?;
    let _slot = app
        .source_slots
        .try_acquire()
        .map_err(|_| Error::unavailable("The iBAS connection is busy. Try again shortly."))?;
    let mut tx = app.pool.begin().await?;
    check_actor(&mut tx, &workspace, &run_id, account, Some(TOOL)).await?;
    let mut proposal = row(&mut tx, &workspace, &run_id, account).await?;
    if proposal.status != "pending" {
        return Ok(Json(payload(&proposal)));
    }
    if !connection(&mut tx, &workspace)
        .await?
        .is_some_and(|row| row.revision == proposal.revision)
    {
        return Err(Error::conflict(
            "The iBAS connection changed. Prepare new leads before confirming.",
        ));
    }
    sqlx::query("UPDATE odoo_lead_actions SET status='processing',confirmed_at=now() WHERE workspace=$1 AND run_id=$2")
        .bind(&workspace).bind(&run_id).execute(&mut *tx).await?;
    tx.commit().await?;

    let result = save_leads(&app, &workspace, &run_id, &mut proposal).await;
    proposal.status = if result.is_ok() {
        "completed"
    } else {
        "incomplete"
    }
    .into();
    sqlx::query("UPDATE odoo_lead_actions SET status=$3 WHERE workspace=$1 AND run_id=$2")
        .bind(&workspace)
        .bind(&run_id)
        .bind(&proposal.status)
        .execute(&app.pool)
        .await?;
    Ok(Json(payload(&proposal)))
}

async fn save_leads(
    app: &App,
    workspace: &str,
    run_id: &str,
    proposal: &mut StateRow,
) -> Result<()> {
    // Take workspace and connection locks in the same order as connection changes.
    // The workspace lock permits the separate requests that record individual write receipts.
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT id FROM workspaces WHERE id=$1 FOR KEY SHARE")
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await?;
    let connection = connection(&mut tx, workspace)
        .await?
        .filter(|row| row.revision == proposal.revision)
        .ok_or_else(|| Error::conflict("The iBAS connection changed."))?;
    let session = connection.session(app, workspace).await?;
    if session.company().await? != connection.company_id {
        return Err(Error::conflict(
            "The iBAS integration user's company changed.",
        ));
    }
    for lead in &proposal.leads.0 {
        let receipt = save_lead(app, workspace, &connection, &session, lead).await?;
        proposal.receipts.0.push(receipt);
        sqlx::query("UPDATE odoo_lead_actions SET receipts=$3 WHERE workspace=$1 AND run_id=$2")
            .bind(workspace)
            .bind(run_id)
            .bind(DbJson(&proposal.receipts.0))
            .execute(&app.pool)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn save_lead(
    app: &App,
    workspace: &str,
    connection: &Connection,
    session: &Session,
    lead: &Lead,
) -> Result<Receipt> {
    let company = connection.company_id;
    let fingerprint = Sha256::digest(lead.company.to_lowercase().as_bytes());
    let company_name = lead
        .company
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let mut domain = vec![json!(["company_id", "=", company])];
    if let Some(email) = &lead.email {
        domain.push(json!("|"));
        domain.push(json!(["email_from", "=ilike", email.replace('_', "\\_")]));
    }
    domain.push(json!(["partner_name", "=ilike", company_name]));
    let search = session.execute(
        "crm.lead", "search", json!([domain]),
        json!({"limit":1,"order":"id asc","context":{"force_company":company,"allowed_company_ids":[company],"active_test":false}}),
    ).await?;
    if let Some(id) = search.get(0).and_then(Value::as_i64).filter(|id| *id > 0) {
        return Ok(receipt(connection, lead, id, true));
    }
    if !search.as_array().is_some_and(Vec::is_empty) {
        return Err(unavailable());
    }
    // Reserve before a create. An ambiguous timeout never causes an automatic duplicate.
    let reserved = sqlx::query("INSERT INTO odoo_lead_dispatches(workspace,revision,fingerprint) VALUES($1,$2,$3) ON CONFLICT(workspace,revision,fingerprint) DO NOTHING")
        .bind(workspace).bind(connection.revision).bind(fingerprint.as_slice()).execute(&app.pool).await?.rows_affected();
    if reserved == 0 {
        let existing: Option<i64> = sqlx::query_scalar("SELECT record_id FROM odoo_lead_dispatches WHERE workspace=$1 AND revision=$2 AND fingerprint=$3")
            .bind(workspace).bind(connection.revision).bind(fingerprint.as_slice()).fetch_one(&app.pool).await?;
        return existing
            .map(|id| receipt(connection, lead, id, true))
            .ok_or_else(|| Error::conflict("A previous iBAS write is still being verified."));
    }
    let outcome = session.execute(
        "crm.lead", "create",
        json!([{"name":lead.title,"partner_name":lead.company,"type":"lead","description":lead.fit,
            "company_id":company,"user_id":false,"contact_name":lead.contact.as_ref().map_or_else(||json!(false),|value|json!(value)),
            "email_from":lead.email.as_ref().map_or_else(||json!(false),|value|json!(value))}]),
        json!({"context":{"force_company":company,"allowed_company_ids":[company],"tracking_disable":true,"mail_create_nosubscribe":true,"mail_notify_force_send":false}}),
    ).await;
    if matches!(outcome, Err(RpcFailure::Rejected)) {
        sqlx::query("DELETE FROM odoo_lead_dispatches WHERE workspace=$1 AND revision=$2 AND fingerprint=$3 AND record_id IS NULL")
            .bind(workspace).bind(connection.revision).bind(fingerprint.as_slice()).execute(&app.pool).await?;
    }
    let id = outcome?
        .as_i64()
        .filter(|id| *id > 0)
        .ok_or_else(unavailable)?;
    sqlx::query("UPDATE odoo_lead_dispatches SET record_id=$4 WHERE workspace=$1 AND revision=$2 AND fingerprint=$3")
        .bind(workspace).bind(connection.revision).bind(fingerprint.as_slice()).bind(id).execute(&app.pool).await?;
    let confirmed = session.execute(
        "crm.lead", "read", json!([[id]]),
        json!({"fields":["id","type","company_id"],"context":{"force_company":company,"allowed_company_ids":[company]}}),
    ).await?;
    if confirmed[0]["id"].as_i64() != Some(id)
        || confirmed[0]["type"] != "lead"
        || confirmed[0]["company_id"][0].as_i64() != Some(company)
    {
        return Err(unavailable());
    }
    Ok(receipt(connection, lead, id, false))
}

fn receipt(connection: &Connection, lead: &Lead, id: i64, existing: bool) -> Receipt {
    Receipt {
        company: lead.company.clone(),
        record_id: id,
        url: connection.record_url("crm.lead", id),
        existing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lead_confirmation_contains_only_validated_fields_for_unique_companies() {
        let base = json!({"company":" Northwind ","title":"Northwind reach trucks","fit":"Cavite cold chain","email":"OPERATIONS@example.net"});
        let leads = clean_proposal(&json!({"leads":[base.clone()]})).unwrap();
        assert_eq!(leads[0].company, "Northwind");
        assert_eq!(leads[0].email.as_deref(), Some("operations@example.net"));
        assert!(clean_proposal(&json!({"leads":[base.clone(),base.clone()]})).is_err());
        let mut override_fields = base;
        override_fields["company_id"] = json!(1);
        assert!(clean_proposal(&json!({"leads":[override_fields]})).is_err());
    }
}
