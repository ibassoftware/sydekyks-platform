use crate::{
    error::{Error, Result},
    model::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction, types::Json};
use uuid::Uuid;

pub async fn load(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    lock: bool,
) -> Result<(Workspace, i64)> {
    let statement = if lock {
        "SELECT data, version FROM workspaces WHERE id=$1 FOR UPDATE"
    } else {
        "SELECT data, version FROM workspaces WHERE id=$1"
    };
    let (Json(data), version) = sqlx::query_as::<_, (Json<Workspace>, i64)>(statement)
        .bind(workspace)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(Error::missing)?;
    Ok((data, version))
}

pub async fn actor(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &Workspace,
    account: Uuid,
) -> Result<Person> {
    let person: String =
        sqlx::query_scalar("SELECT person FROM memberships WHERE workspace=$1 AND account=$2")
            .bind(&workspace.id)
            .bind(account)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(Error::missing)?;
    workspace
        .people
        .iter()
        .find(|p| p.id == person && !p.invited)
        .cloned()
        .ok_or_else(Error::missing)
}

pub async fn membership(pool: &PgPool, workspace: &str, account: Uuid) -> Result<()> {
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM memberships WHERE workspace=$1 AND account=$2)",
    )
    .bind(workspace)
    .bind(account)
    .fetch_one(pool)
    .await?;
    if allowed {
        Ok(())
    } else {
        Err(Error::missing())
    }
}

pub async fn save(tx: &mut Transaction<'_, Postgres>, workspace: &Workspace) -> Result<i64> {
    let version = sqlx::query_scalar(
        "UPDATE workspaces SET data=$2, version=version+1 WHERE id=$1 RETURNING version",
    )
    .bind(&workspace.id)
    .bind(Json(workspace))
    .fetch_one(&mut **tx)
    .await?;
    Ok(version)
}

pub async fn journal(tx: &mut Transaction<'_, Postgres>, workspace: &str, run: &Run) -> Result<()> {
    sqlx::query("INSERT INTO credit_journal(workspace,run_id,status,llm,tools,execution,held) VALUES ($1,$2,$3,$4,$5,$6,$7)")
        .bind(workspace).bind(&run.id).bind(&run.status).bind(run.charge.llm).bind(run.charge.tools)
        .bind(run.charge.execution).bind(run.hold).execute(&mut **tx).await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct SeedAccounts {
    pub accounts: Vec<SeedAccount>,
}
#[derive(Deserialize)]
pub struct SeedAccount {
    pub email: String,
    pub person: String,
    pub password: String,
}

pub async fn seed(pool: &PgPool, accounts: SeedAccounts) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(5172301)")
        .execute(&mut *tx)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspaces)")
        .fetch_one(&mut *tx)
        .await?;
    if exists {
        return Ok(());
    }
    let fixture: Vec<Workspace> = serde_json::from_str(include_str!("../seed.json"))?;
    for mut workspace in fixture {
        workspace.rebase_seed_dates();
        sqlx::query("INSERT INTO workspaces(id,data) VALUES ($1,$2)")
            .bind(&workspace.id)
            .bind(Json(&workspace))
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO funding_journal(workspace,amount,reason) VALUES ($1,$2,'Manual alpha seed')")
            .bind(&workspace.id).bind(workspace.funded).execute(&mut *tx).await?;
        for p in &workspace.people {
            let seed = accounts
                .accounts
                .iter()
                .find(|entry| entry.email == p.email && entry.person == p.id)
                .ok_or_else(|| {
                    anyhow::anyhow!("A seed account is missing from the private access file.")
                })?;
            let existing: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM accounts WHERE email=$1")
                    .bind(&p.email)
                    .fetch_optional(&mut *tx)
                    .await?;
            let account = if let Some(id) = existing {
                id
            } else {
                let id = Uuid::new_v4();
                let password = crate::auth::hash(&seed.password)
                    .map_err(|_| anyhow::anyhow!("Unable to hash seed password."))?;
                sqlx::query("INSERT INTO accounts(id,email,password_hash) VALUES ($1,$2,$3)")
                    .bind(id)
                    .bind(&p.email)
                    .bind(password)
                    .execute(&mut *tx)
                    .await?;
                id
            };
            sqlx::query("INSERT INTO memberships(workspace,account,person) VALUES ($1,$2,$3)")
                .bind(&workspace.id)
                .bind(account)
                .bind(&p.id)
                .execute(&mut *tx)
                .await?;
        }
        for run in &workspace.runs {
            journal(&mut tx, &workspace.id, run)
                .await
                .map_err(|_| anyhow::anyhow!("Unable to initialize run history."))?;
        }
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct Provision {
    workspace: String,
    email: String,
    password: String,
}

pub async fn provision(pool: &PgPool, request: Provision) -> Result<()> {
    let mut tx = pool.begin().await?;
    let (mut workspace, _) = load(&mut tx, &request.workspace, true).await?;
    let email = request.email.trim().to_lowercase();
    let person = workspace
        .people
        .iter_mut()
        .find(|person| person.email == email && person.invited)
        .ok_or_else(|| {
            Error::bad("Create a workspace invitation before provisioning this account.")
        })?;
    let actor_id = person.id.clone();
    let previous: Option<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE email=$1")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    let account = if let Some(id) = previous {
        id
    } else {
        if request.password.len() < 16 || request.password.len() > 256 {
            return Err(Error::bad(
                "New alpha passwords must contain 16 to 256 characters.",
            ));
        }
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,email,password_hash) VALUES ($1,$2,$3)")
            .bind(id)
            .bind(&email)
            .bind(crate::auth::hash(&request.password)?)
            .execute(&mut *tx)
            .await?;
        id
    };
    sqlx::query("INSERT INTO memberships(workspace,account,person) VALUES ($1,$2,$3)")
        .bind(&workspace.id)
        .bind(account)
        .bind(actor_id)
        .execute(&mut *tx)
        .await?;
    person.invited = false;
    save(&mut tx, &workspace).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct Funding {
    pub workspace: String,
    pub request_id: String,
    pub units: i64,
    pub reason: String,
    #[serde(default)]
    pub start_new_period: bool,
}

pub async fn fund(pool: &PgPool, request: Funding) -> Result<()> {
    let mut tx = pool.begin().await?;
    fund_in(&mut tx, request).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn fund_in(tx: &mut Transaction<'_, Postgres>, request: Funding) -> Result<()> {
    let request_id = request.request_id.trim();
    if request_id.is_empty() || request_id.len() > 128 || request_id.chars().any(char::is_control) {
        return Err(Error::bad(
            "Use a stable funding request ID of up to 128 characters.",
        ));
    }
    if !(1..=100_000_000).contains(&request.units)
        || request.reason.trim().is_empty()
        || request.reason.len() > 500
    {
        return Err(Error::bad(
            "Enter valid integer credit units and a funding reason.",
        ));
    }
    let (mut workspace, _) = load(tx, &request.workspace, true).await?;
    let previous: Option<(i64,String,bool)> = sqlx::query_as(
        "SELECT amount,reason,start_new_period FROM funding_journal WHERE workspace=$1 AND request_id=$2"
    ).bind(&workspace.id).bind(request_id).fetch_optional(&mut **tx).await?;
    if let Some((units, reason, new_period)) = previous {
        if units != request.units
            || reason != request.reason.trim()
            || new_period != request.start_new_period
        {
            return Err(Error::conflict(
                "This funding ID already identifies a different grant.",
            ));
        }
        return Ok(());
    }
    if request.start_new_period {
        if workspace.ledger().1 != 0 {
            return Err(Error::conflict(
                "Resolve existing holds before starting a new period.",
            ));
        }
        if workspace.current_period(&now()) {
            return Err(Error::conflict(
                "The current funded period is still active.",
            ));
        }
        let start = chrono::Utc::now();
        workspace.period_start = start.to_rfc3339();
        workspace.period_end = (start + chrono::Months::new(1)).to_rfc3339();
        workspace.opening_charges = Charge::default();
        workspace.funded = request.units;
    } else {
        if !workspace.current_period(&now()) {
            return Err(Error::conflict(
                "An expired period needs an explicit new funded period.",
            ));
        }
        workspace.funded = workspace
            .funded
            .checked_add(request.units)
            .filter(|value| *value <= 100_000_000)
            .ok_or_else(|| Error::bad("Funded amount exceeds the alpha limit."))?;
    }
    sqlx::query("INSERT INTO funding_journal(workspace,amount,reason,request_id,start_new_period) VALUES ($1,$2,$3,$4,$5)")
        .bind(&workspace.id).bind(request.units).bind(request.reason.trim()).bind(request_id)
        .bind(request.start_new_period).execute(&mut **tx).await?;
    save(tx, &workspace).await?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub tenant: Workspace,
    pub mission_reports: Vec<crate::mission_reports::Item>,
    pub person: Person,
    pub revision: i64,
    pub credit_summary: Option<Value>,
}

pub fn view(data: &Workspace, actor: Person, revision: i64) -> View {
    let mut safe = data.clone();
    let mut mission_reports = Vec::new();
    for run in &mut safe.runs {
        if let Some(report) = run.mission_report.take()
            && crate::mission_reports::visible(data, &actor, run)
        {
            mission_reports.push(crate::mission_reports::Item {
                run_id: run.id.clone(),
                report,
            });
        }
        for step in &mut run.analysis_steps {
            step.supplier_microusd = None;
            if actor.role == Role::Partner {
                step.sandbox_price = None;
                step.app_price = None;
            } else if let Some(price) = &mut step.sandbox_price {
                price.list_microusd = None;
            }
            if let Some(price) = step.app_price.as_mut() {
                if let Some(usage) = price.icypeas.as_mut() {
                    usage.unit_microusd = None;
                }
                price.list_microusd = None;
            }
            if let Some(usage) = &mut step.usage {
                if actor.role != Role::Partner {
                    step.model_credits = usage
                        .pricing
                        .as_ref()
                        .and_then(|p| p.unrounded(usage))
                        .map(crate::meter::display_credits);
                }
                usage.pricing = None;
            }
        }
        if let Some(usage) = run.model_usage.as_mut() {
            usage.pricing = None;
        }
    }
    mission_reports.sort_by(|a, b| b.report.created_at.cmp(&a.report.created_at));
    safe.runs.retain(|run| data.can_run_read(&actor, run));
    safe.approvals.retain_mut(|approval| {
        let can_review = data.can_review(&actor, approval);
        approval.can_review = Some(can_review);
        can_review
            || actor.role == Role::Owner
            || data.runs.iter().any(|run| {
                run.id == approval.run_id
                    && run.kind == "Chat"
                    && run.by == actor.id
                    && data
                        .agent(&run.agent_id)
                        .is_some_and(|a| a.can_chat(&actor))
            })
    });
    safe.chat_sessions.retain(|key, _| {
        key.rsplit_once('/').is_some_and(|(agent, person)| {
            person == actor.id && data.agent(agent).is_some_and(|a| a.can_chat(&actor))
        })
    });
    safe.chats.retain(|key, _| {
        key.rsplit_once('/').is_some_and(|(agent, person)| {
            person == actor.id
                && data
                    .agent(agent)
                    .is_some_and(|agent| agent.can_chat(&actor))
        })
    });
    safe.agent_list.retain(|agent| {
        if actor.role == Role::Partner {
            return agent.state != "Draft";
        }
        agent.can_chat(&actor)
    });
    for agent in &mut safe.agent_list {
        if !agent.can_edit(&actor) {
            agent.live_app_reads.clear();
            let mut minimal = agent.current().clone();
            minimal.instructions.clear();
            minimal.connection_id.clear();
            minimal.catalog_selections.clear();
            minimal.per_run = 0;
            minimal.monthly = 0;
            agent.draft = minimal;
            agent.versions.clear();
        }
    }
    let visible_source_ids: std::collections::HashSet<_> = data
        .sources
        .iter()
        .filter(|source| source.status == "Ready" && data.can_source(&actor, source))
        .map(|source| &source.id)
        .collect();
    let unavailable_runs: std::collections::HashSet<_> = data
        .runs
        .iter()
        .filter(|run| {
            run.status != "Blocked"
                && run
                    .cited_source_ids
                    .iter()
                    .any(|id| !visible_source_ids.contains(id))
        })
        .map(|run| run.id.as_str())
        .collect();
    for run in &mut safe.runs {
        if run.status == "Completed"
            && run.approval_id.is_none()
            && unavailable_runs.contains(run.id.as_str())
        {
            run.note =
                "This result used a source that is no longer available to your account.".into();
        }
    }
    for message in safe.chats.values_mut().flatten() {
        if message
            .run_id
            .as_deref()
            .is_some_and(|id| unavailable_runs.contains(id))
            || message
                .citations
                .iter()
                .any(|citation| !visible_source_ids.contains(&citation.source_id))
        {
            message.text =
                "This response used a source that is no longer available to your account.".into();
            message.attachments.clear();
            if let Some(run) = safe
                .runs
                .iter_mut()
                .find(|run| message.run_id.as_deref() == Some(&run.id))
            {
                run.note = message.text.clone();
            }
        }
        for citation in &mut message.citations {
            if !visible_source_ids.contains(&citation.source_id) {
                citation.excerpt.clear();
            }
        }
    }
    for approval in &mut safe.approvals {
        if unavailable_runs.contains(approval.run_id.as_str())
            || approval
                .citations
                .iter()
                .any(|citation| !visible_source_ids.contains(&citation.source_id))
        {
            if approval.kind == ApprovalKind::Decision {
                approval.subject = "Review request".into();
            }
            approval.body =
                "This draft used a source that is no longer available to your account.".into();
        }
        for citation in &mut approval.citations {
            if !visible_source_ids.contains(&citation.source_id) {
                citation.excerpt.clear();
            }
        }
    }
    // Historical records retain the original grants for the access checks above.
    // The active workspace and agent editor expose no built-in library.
    safe.sources.clear();
    for agent in &mut safe.agent_list {
        agent.draft.source_ids.clear();
        for version in &mut agent.versions {
            version.config.source_ids.clear();
        }
    }
    let is_owner = actor.role == Role::Owner;
    let credit_summary = is_owner.then(|| {
        let (used, held) = data.ledger();
        let agent_spend: Vec<_> = data.agent_list.iter().map(|agent| json!({
            "name": agent.current().name, "total": data.runs.iter()
                .filter(|run| run.agent_id == agent.id && data.current_period(&run.at))
                .map(|run| run.charge.total()).sum::<i64>()
        })).collect();
        json!({"charged": used, "used": used.total(), "committed": held, "available": data.available(), "agentSpend": agent_spend})
    });
    safe.notifications.retain(|key, _| key == &actor.id);
    safe.suppression.clear();
    if !is_owner {
        safe.funded = 0;
        safe.opening_charges = Charge::default();
        safe.billing_requests.clear();
        safe.plan.clear();
        safe.period_start.clear();
        safe.period_end.clear();
    }
    if !actor.can_connect() {
        for connection in &mut safe.connections {
            connection.account.clear();
        }
        safe.composio_available = false;
        safe.composio_status = None;
    }
    if actor.role == Role::Partner {
        for run in &mut safe.runs {
            run.charge = Charge::default();
            run.quote = Charge::default();
            run.hold = 0;
        }
    }
    View {
        mission_reports,
        tenant: safe,
        person: actor,
        revision,
        credit_summary,
    }
}
