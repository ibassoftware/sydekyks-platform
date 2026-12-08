use crate::{
    App, auth, db,
    error::{Error, Result},
    model::*,
    provider,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use std::{collections::BTreeMap, sync::LazyLock};

static HERO_PORTRAITS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../hero-portraits.json"))
        .expect("valid hero portrait catalog")
});

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Command {
    CreateAgent {
        template: String,
    },
    SaveAgent {
        agent_id: String,
        config: AgentConfig,
        #[serde(default)]
        publish: bool,
        #[serde(default)]
        authorize_app_reads: bool,
    },
    AgentState {
        agent_id: String,
        active: bool,
    },
    Rollback {
        agent_id: String,
        version: i32,
    },
    Trigger {
        agent_id: String,
        enabled: bool,
    },
    RequestMessageReview {
        agent_id: String,
        message_id: String,
    },
    EditApproval {
        approval_id: String,
        revision: i32,
        subject: String,
        body: String,
    },
    ReviewApproval {
        approval_id: String,
        revision: i32,
        approve: bool,
    },
    ClearChat {
        agent_id: String,
        session: String,
        last_message_id: Option<String>,
    },
    CancelRun {
        run_id: String,
    },
    ReconcileCapture {
        run_id: String,
    },
    WorkspaceSettings {
        name: String,
        email: String,
        timezone: String,
    },
    Notifications {
        key: String,
        enabled: bool,
    },
    ProviderDefault {
        provider: Provider,
    },
    #[serde(rename = "openai_connect")]
    OpenAIConnect {
        mode: String,
        key: Option<String>,
    },
    #[serde(rename = "openai_state")]
    OpenAIState {
        action: String,
    },
    BillingRequest {
        kind: String,
        units: Option<i64>,
        plan: Option<String>,
    },
    CaptureConnect {
        app: String,
        account: String,
    },
    CaptureState {
        connection_id: String,
        action: String,
    },
    Invite {
        name: String,
        email: String,
        role: Role,
    },
    SetRole {
        person_id: String,
        role: Role,
    },
}

pub fn limited(value: &str, max: usize, empty: bool) -> Result<String> {
    let value = value.trim();
    if value.len() <= max && (empty || !value.is_empty()) {
        Ok(value.into())
    } else {
        Err(Error::bad(
            "A required field is missing or longer than the alpha supports.",
        ))
    }
}

pub fn email(value: &str, synthetic_only: bool) -> Result<String> {
    let value = limited(value, 254, false)?.to_lowercase();
    if value.split_once('@').is_some_and(|(user, domain)| {
        !user.is_empty()
            && !user.contains('@')
            && !domain.contains('@')
            && domain.contains('.')
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-@".contains(&b))
            && (!synthetic_only || domain.ends_with(".example"))
    }) {
        Ok(value)
    } else {
        Err(Error::bad(if synthetic_only {
            "Use a synthetic .example email address."
        } else {
            "Enter a valid email address."
        }))
    }
}

pub fn allow(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::forbidden()) }
}

fn index<T>(slice: &[T], predicate: impl FnMut(&T) -> bool) -> Result<usize> {
    slice.iter().position(predicate).ok_or_else(Error::missing)
}

pub async fn decorate(
    app: &App,
    tx: &mut Transaction<'_, Postgres>,
    workspace: &mut Workspace,
) -> Result<()> {
    workspace.managed_mode = if app.config.managed_mode == "test" {
        "test"
    } else if app.price_watch.blocked() || !app.config.managed_ready(chrono::Utc::now()) {
        "unconfigured"
    } else {
        "live"
    }
    .into();
    workspace.composio_available = app.config.composio_apps_enabled
        && !app.config.composio_key.is_empty()
        && !app.config.composio_gmail_auth_config.is_empty();
    workspace.composio_status = sqlx::query_scalar(
        "SELECT status FROM composio_links WHERE workspace=$1 AND toolkit='gmail'",
    )
    .bind(&workspace.id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(())
}

pub async fn view(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
) -> Result<Json<db::View>> {
    let account = auth::account(&app, &headers).await?;
    db::membership(&app.pool, &workspace, account).await?;
    let mut tx = app.pool.begin().await?;
    let (mut workspace, revision) = db::load(&mut tx, &workspace, false).await?;
    let actor = db::actor(&mut tx, &workspace, account).await?;
    decorate(&app, &mut tx, &mut workspace).await?;
    Ok(Json(db::view(&workspace, actor, revision)))
}

pub async fn apply(
    State(app): State<App>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
    Json(command): Json<Command>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = auth::account(&app, &headers).await?;
    db::membership(&app.pool, &workspace_id, account).await?;

    if let Command::OpenAIConnect { mode, key } = &command
        && mode == "live"
    {
        let mut tx = app.pool.begin().await?;
        let (workspace, _) = db::load(&mut tx, &workspace_id, false).await?;
        allow(db::actor(&mut tx, &workspace, account).await?.can_connect())?;
        drop(tx);
        provider::test_openai(&app, &limited(key.as_deref().unwrap_or(""), 512, false)?).await?;
    }

    let mut tx = app.pool.begin().await?;
    let (mut workspace, _) = db::load(&mut tx, &workspace_id, true).await?;
    let actor = db::actor(&mut tx, &workspace, account).await?;
    let result = mutate(&app, &mut tx, &mut workspace, &actor, command).await?;
    let revision = db::save(&mut tx, &workspace).await?;
    decorate(&app, &mut tx, &mut workspace).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"result":result,"view":db::view(&workspace,actor,revision)}),
    ))
}

fn agent_template(ws: &Workspace, actor: &Person, template: &str) -> Result<Agent> {
    let (name, job, art, instructions) = match template {
        "sales" => (
            "Atlas",
            "Inbound sales assistant",
            "atlas",
            "Read eligible incoming inquiries. Use any sales guidance supplied for the task. Draft a concise reply for a person to approve.",
        ),
        "recruiter" => (
            "Flux",
            "Recruiting assistant",
            "flux",
            "Compare candidate evidence with the role brief. Cite examples and identify gaps. Leave screening decisions to the recruiting team.",
        ),
        "qa" => (
            "Moxie",
            "English call QA reviewer",
            "moxie",
            "Use authorized transcripts and the coaching rubric to review wording, clarity, and issue resolution. Cite examples and suggest coaching. Pronunciation requires audio.",
        ),
        "blank" => ("", "", "rivet", ""),
        _ => return Err(Error::bad("Choose a supported agent template.")),
    };
    let owner = ws
        .people
        .iter()
        .find(|item| item.role == Role::Owner)
        .ok_or_else(Error::missing)?;
    let name = if !name.is_empty()
        && ws
            .agent_list
            .iter()
            .any(|agent| agent.current().name == name)
    {
        format!("{name} Studio")
    } else {
        name.to_string()
    };
    let mut chat_ids = vec![owner.id.clone()];
    if actor.id != owner.id {
        chat_ids.push(actor.id.clone());
    }
    Ok(Agent {
        id: id(),
        state: "Draft".into(),
        current_version: 0,
        versions: vec![],
        trigger: Trigger::default(),
        live_app_reads: vec![],
        custom_portrait: None,
        draft: AgentConfig {
            name,
            job: job.into(),
            instructions: instructions.into(),
            template: template.into(),
            art: art.into(),
            source_ids: vec![],
            catalog_selections: vec![],
            connection_id: String::new(),
            allow_draft: template == "sales",
            chat_ids,
            reviewer_ids: vec![owner.id.clone()],
            per_run: 350,
            monthly: 5_500,
            daily_replies: 25,
            provider: ws.provider_default,
        },
    })
}

fn validate_agent(
    ws: &Workspace,
    actor: &Person,
    agent: &Agent,
    config: &mut AgentConfig,
    publish: bool,
) -> Result<()> {
    allow(agent.can_edit(actor))?;
    config.name = limited(&config.name, 200, !publish)?;
    config.job = limited(&config.job, 400, !publish)?;
    config.instructions = limited(&config.instructions, 20_000, !publish)?;
    config.template = agent.draft.template.clone();
    if !HERO_PORTRAITS.contains_key(&config.art)
        || !(1..=100_000_000).contains(&config.per_run)
        || config.monthly < config.per_run
        || config.monthly > 100_000_000
        || !(1..=1000).contains(&config.daily_replies)
    {
        return Err(Error::bad(
            "Check the portrait and the per-run, monthly and daily limits.",
        ));
    }
    // Draft selections cannot grant execution. Only an explicit owner publication grants app reads.
    let mut selected = std::collections::HashSet::new();
    if config.catalog_selections.len() > 50
        || config.catalog_selections.iter().any(|item| {
            !alpha_composio::catalog::slug_ok(&item.toolkit)
                || !matches!(item.kind.as_str(), "tools" | "triggers")
                || item.slug.is_empty()
                || item.slug.len() > 200
                || !item
                    .slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                || item.name.is_empty()
                || item.name.chars().count() > 150
                || item.name.chars().any(char::is_control)
                || !selected.insert((&item.toolkit, &item.kind, &item.slug))
        })
    {
        return Err(Error::bad(
            "Select up to 50 distinct catalog tools and triggers.",
        ));
    }
    if !config.source_ids.is_empty() {
        return Err(Error::bad(
            "Built-in knowledge sources have been retired. Reload the agent to save your changes.",
        ));
    }
    if !config.connection_id.is_empty()
        && !ws
            .connections
            .iter()
            .any(|connection| connection.id == config.connection_id)
    {
        return Err(Error::bad("Choose a connection from this workspace."));
    }
    if actor.role != Role::Owner {
        config.chat_ids = agent.draft.chat_ids.clone();
        config.reviewer_ids = agent.draft.reviewer_ids.clone();
    }
    for ids in [&mut config.chat_ids, &mut config.reviewer_ids] {
        ids.sort();
        ids.dedup();
        if ids.iter().any(|id| {
            !ws.people
                .iter()
                .any(|person| person.id == *id && person.role != Role::Partner && !person.invited)
        }) {
            return Err(Error::bad("Grant access to active workspace teammates."));
        }
    }
    if publish
        && config.provider == Provider::Openai
        && ws
            .provider_links
            .get("openai")
            .is_none_or(|state| state != "Connected")
    {
        return Err(Error::bad("Connect OpenAI before publishing this agent."));
    }
    Ok(())
}

fn seat_limit(workspace: &Workspace) -> usize {
    match workspace.plan.as_str() {
        "Starter" => 10,
        "Growth" => 30,
        "Scale" => 100,
        _ => 10,
    }
}

async fn mutate(
    app: &App,
    tx: &mut Transaction<'_, Postgres>,
    ws: &mut Workspace,
    actor: &Person,
    command: Command,
) -> Result<Value> {
    match command {
        Command::CreateAgent { template } => {
            allow(actor.can_build())?;
            if ws.agent_list.len() >= 150 {
                return Err(Error::bad(
                    "The workspace has reached the alpha agent limit.",
                ));
            }
            let agent = agent_template(ws, actor, &template)?;
            let agent_id = agent.id.clone();
            ws.agent_list.insert(0, agent);
            return Ok(json!(agent_id));
        }
        Command::SaveAgent {
            agent_id,
            mut config,
            publish,
            authorize_app_reads,
        } => {
            let i = index(&ws.agent_list, |agent| agent.id == agent_id)?;
            validate_agent(ws, actor, &ws.agent_list[i], &mut config, publish)?;
            if authorize_app_reads {
                allow(publish && actor.role == Role::Owner)?;
            }
            let can_trigger = config.allow_draft && ws.mailbox(&config).is_some();
            let agent = &mut ws.agent_list[i];
            agent.draft = config.clone();
            if publish {
                if agent.versions.len() >= 100 {
                    return Err(Error::conflict(
                        "This agent reached the alpha version limit.",
                    ));
                }
                let reads: Vec<_> = config
                    .catalog_selections
                    .iter()
                    .filter(|s| s.kind == "tools")
                    .map(|s| format!("{}/{}", s.toolkit, s.slug))
                    .collect();
                if authorize_app_reads {
                    agent.live_app_reads = reads;
                } else {
                    agent.live_app_reads.retain(|slug| reads.contains(slug));
                }
                let number = agent
                    .versions
                    .iter()
                    .map(|version| version.number)
                    .max()
                    .unwrap_or(0)
                    + 1;
                agent.versions.insert(
                    0,
                    Version {
                        number,
                        at: now(),
                        config,
                    },
                );
                agent.current_version = number;
                agent.state = "Active".into();
                if !can_trigger {
                    agent.trigger.enabled = false;
                }
            }
        }
        Command::AgentState { agent_id, active } => {
            let i = index(&ws.agent_list, |agent| agent.id == agent_id)?;
            let agent = &mut ws.agent_list[i];
            allow(agent.can_edit(actor))?;
            if agent.current_version == 0 {
                return Err(Error::bad("Publish an agent before changing its state."));
            }
            agent.state = if active { "Active" } else { "Paused" }.into();
            if !active {
                sqlx::query("UPDATE agent_schedules SET enabled=false, revision=$3, lease_until=NULL WHERE workspace=$1 AND agent=$2 AND enabled")
                    .bind(&ws.id).bind(&agent_id).bind(uuid::Uuid::new_v4()).execute(&mut **tx).await?;
                agent.trigger.enabled = false;
            }
        }
        Command::Rollback { agent_id, version } => {
            let i = index(&ws.agent_list, |agent| agent.id == agent_id)?;
            let agent = &ws.agent_list[i];
            allow(agent.can_edit(actor))?;
            let target = agent
                .versions
                .iter()
                .find(|item| item.number == version)
                .ok_or_else(Error::missing)?;
            let enabled = agent.trigger.enabled
                && target.config.allow_draft
                && ws.mailbox(&target.config).is_some();
            ws.agent_list[i].current_version = version;
            ws.agent_list[i].trigger.enabled = enabled;
        }
        Command::Trigger { agent_id, enabled } => {
            let i = index(&ws.agent_list, |agent| agent.id == agent_id)?;
            let agent = &ws.agent_list[i];
            allow(agent.can_edit(actor))?;
            if enabled
                && (agent.state != "Active"
                    || !agent.current().allow_draft
                    || ws.mailbox(agent.current()).is_none())
            {
                return Err(Error::bad(
                    "Publish an active agent with capture Gmail connected and drafting enabled.",
                ));
            }
            ws.agent_list[i].trigger.enabled = enabled;
        }
        Command::RequestMessageReview {
            agent_id,
            message_id,
        } => {
            let (i, proposal) =
                crate::review_requests::from_message(ws, actor, &agent_id, &message_id)?;
            if ws.runs[i].approval_id.is_none() {
                crate::review_requests::queue(ws, i, actor, proposal)?;
                db::journal(tx, &ws.id, &ws.runs[i]).await?;
            }
            return Ok(json!(ws.runs[i].approval_id));
        }
        Command::EditApproval {
            approval_id,
            revision,
            subject,
            body,
        } => {
            let i = approval_index(ws, actor, &approval_id, revision)?;
            let approval = &mut ws.approvals[i];
            approval.subject = limited(&subject, 320, false)?;
            approval.body = limited(&body, 20_000, false)?;
            approval.revision += 1;
        }
        Command::ReviewApproval {
            approval_id,
            revision,
            approve,
        } => {
            review(tx, ws, actor, &approval_id, revision, approve).await?;
        }
        Command::ClearChat {
            agent_id,
            session,
            last_message_id,
        } => {
            let agent = ws.agent(&agent_id).ok_or_else(Error::missing)?;
            allow(agent.can_chat(actor) && agent.state != "Draft")?;
            let key = chat_key(&agent_id, &actor.id);
            if ws.chat_sessions.get(&key).map(String::as_str).unwrap_or("") != session
                || ws.chats.get(&key).and_then(|m| m.last()).map(|m| &m.id)
                    != last_message_id.as_ref()
            {
                return Err(Error::conflict(
                    "This chat changed. Refresh it before clearing.",
                ));
            }
            if ws
                .runs
                .iter()
                .any(|r| r.by == actor.id && r.agent_id == agent_id && r.status == "Running")
            {
                return Err(Error::conflict(
                    "Wait for the active run to finish before clearing this chat.",
                ));
            }
            crate::analysis_files::reset_session(tx, &ws.id, &actor.id, &agent_id).await?;
            ws.chats.remove(&key);
            ws.chat_sessions.insert(key, id());
        }
        Command::CancelRun { run_id } => {
            let i = index(&ws.runs, |run| {
                run.id == run_id && ws.can_run_read(actor, run)
            })?;
            let j = index(&ws.approvals, |approval| {
                approval.run_id == run_id && approval.status == "Pending"
            })?;
            if ws.runs[i].status != "Needs review"
                || (actor.role != Role::Owner && ws.runs[i].by != actor.id)
            {
                return Err(Error::forbidden());
            }
            ws.approvals[j].status = "Cancelled".into();
            let run = &mut ws.runs[i];
            run.status = "Cancelled".into();
            run.hold = 0;
            run.note = "Review request cancelled.".into();
            db::journal(tx, &ws.id, run).await?;
        }
        Command::ReconcileCapture { run_id } => {
            allow(actor.role == Role::Owner)?;
            let i = index(&ws.runs, |run| run.id == run_id)?;
            let run = &mut ws.runs[i];
            if run.status != "Uncertain" || run.transport != "Seed fixture" {
                return Err(Error::conflict(
                    "This outcome requires verified provider usage and manual operator reconciliation.",
                ));
            }
            run.charge.tools += run.hold;
            run.hold = 0;
            run.status = "Completed".into();
            run.note = "The seeded capture fixture confirmed its original delivery. Receipt CAPTURE-SEED-KESTREL01. No external retry occurred.".into();
            db::journal(tx, &ws.id, run).await?;
        }
        Command::WorkspaceSettings {
            name,
            email: address,
            timezone,
        } => {
            allow(actor.role == Role::Owner)?;
            timezone
                .parse::<chrono_tz::Tz>()
                .map_err(|_| Error::bad("Choose a valid time zone."))?;
            ws.name = limited(&name, 120, false)?;
            ws.workspace_email = email(&address, false)?;
            ws.timezone = timezone;
        }
        Command::Notifications { key, enabled } => {
            let prefs = ws.notifications.entry(actor.id.clone()).or_default();
            match key.as_str() {
                "approvals" => prefs.approvals = enabled,
                "blocked" => prefs.blocked = enabled,
                "digest" => prefs.digest = enabled,
                _ => return Err(Error::bad("Unknown notification preference.")),
            }
        }
        Command::ProviderDefault { provider } => {
            allow(actor.can_connect())?;
            if provider == Provider::Openai {
                provider::resolve(app, tx, &ws.id, provider).await?;
            }
            ws.provider_default = provider;
        }
        Command::OpenAIConnect { mode, key } => {
            allow(actor.can_connect())?;
            let (nonce, secret) = match mode.as_str() {
                "test" if app.config.allow_test_byok => (None, None),
                "live" => {
                    let key = limited(key.as_deref().unwrap_or(""), 512, false)?;
                    let (nonce, secret) = provider::encrypt(app, &ws.id, &key)?;
                    (Some(nonce), Some(secret))
                }
                _ => return Err(Error::bad("Choose an available OpenAI connection mode.")),
            };
            sqlx::query("INSERT INTO provider_links(workspace,mode,status,nonce,ciphertext) VALUES ($1,$2,'connected',$3,$4) ON CONFLICT(workspace) DO UPDATE SET mode=excluded.mode,status='connected',nonce=excluded.nonce,ciphertext=excluded.ciphertext")
                .bind(&ws.id).bind(&mode).bind(nonce).bind(secret).execute(&mut **tx).await?;
            ws.open_ai_mode = Some(mode);
            ws.provider_links
                .insert("openai".into(), "Connected".into());
        }
        Command::OpenAIState { action } => {
            allow(actor.can_connect())?;
            match action.as_str() {
                "test" => {
                    if let provider::Transport::OpenAi(key) =
                        provider::resolve(app, tx, &ws.id, Provider::Openai).await?
                    {
                        provider::test_openai(app, &key).await?;
                    }
                }
                "invalidate_test" if ws.open_ai_mode.as_deref() == Some("test") => {
                    sqlx::query("UPDATE provider_links SET status='invalid' WHERE workspace=$1")
                        .bind(&ws.id)
                        .execute(&mut **tx)
                        .await?;
                    ws.provider_links
                        .insert("openai".into(), "Needs reconnect".into());
                }
                "disconnect" => {
                    sqlx::query("DELETE FROM provider_links WHERE workspace=$1")
                        .bind(&ws.id)
                        .execute(&mut **tx)
                        .await?;
                    ws.provider_links.remove("openai");
                    ws.open_ai_mode = None;
                }
                _ => return Err(Error::bad("This OpenAI action is unavailable.")),
            }
        }
        Command::BillingRequest { kind, units, plan } => {
            allow(actor.role == Role::Owner)?;
            let detail = match kind.as_str() {
                "Funding" => {
                    let units = units
                        .filter(|units| (100..=100_000_000).contains(units))
                        .ok_or_else(|| Error::bad("Request at least 1.00 Credit."))?;
                    format!("{}.{:02} Credits requested", units / 100, units % 100)
                }
                "Plan" => {
                    let plan = plan
                        .filter(|p| {
                            matches!(p.as_str(), "Starter" | "Growth" | "Scale") && p != &ws.plan
                        })
                        .ok_or_else(|| Error::bad("Choose an available reference plan."))?;
                    format!("Client {plan}")
                }
                _ => return Err(Error::bad("Choose a funding or plan request.")),
            };
            if ws
                .billing_requests
                .iter()
                .any(|request| request.kind == kind && request.detail == detail)
            {
                return Err(Error::conflict("An identical request is already pending."));
            }
            ws.billing_requests.insert(
                0,
                BillingRequest {
                    id: id(),
                    kind,
                    detail,
                    by: actor.id.clone(),
                    at: now(),
                },
            );
        }
        Command::CaptureConnect { app, account } => {
            allow(actor.can_connect())?;
            let account = email(&account, true)?;
            if !matches!(app.as_str(), "Gmail" | "Candidate tracker") {
                return Err(Error::bad("Choose a supported capture tool."));
            }
            if let Some(link) = ws.connections.iter_mut().find(|link| link.app == app) {
                link.account = account;
                link.status = "Connected".into();
                link.checked_at = Some(now());
            } else {
                ws.connections.push(Connection {
                    id: id(),
                    app,
                    account,
                    status: "Connected".into(),
                    checked_at: Some(now()),
                });
            }
        }
        Command::CaptureState {
            connection_id,
            action,
        } => {
            allow(actor.can_connect())?;
            let i = index(&ws.connections, |link| link.id == connection_id)?;
            let link = &mut ws.connections[i];
            match action.as_str() {
                "test" if link.status == "Connected" => link.checked_at = Some(now()),
                "revoke" => {
                    link.status = "Revoked".into();
                    for agent in &mut ws.agent_list {
                        if agent.current().connection_id == connection_id {
                            agent.trigger.enabled = false;
                        }
                    }
                }
                _ => return Err(Error::bad("Reconnect this account before testing it.")),
            }
        }
        Command::Invite {
            name,
            email: address,
            role,
        } => {
            allow(actor.role == Role::Owner && role != Role::Owner)?;
            let address = email(&address, false)?;
            if ws.people.iter().any(|person| person.email == address) {
                return Err(Error::conflict(
                    "That person already has a workspace record.",
                ));
            }
            if role != Role::Partner
                && ws.people.iter().filter(|p| p.role != Role::Partner).count() >= seat_limit(ws)
            {
                return Err(Error::conflict(
                    "The workspace ordinary seat limit has been reached.",
                ));
            }
            ws.people.push(Person {
                id: id(),
                name: limited(&name, 120, false)?,
                email: address,
                role,
                color: "violet".into(),
                invited: true,
            });
        }
        Command::SetRole { person_id, role } => {
            allow(actor.role == Role::Owner && role != Role::Owner)?;
            let i = index(&ws.people, |person| person.id == person_id)?;
            allow(ws.people[i].role != Role::Owner)?;
            if role != Role::Partner
                && ws.people[i].role == Role::Partner
                && ws.people.iter().filter(|p| p.role != Role::Partner).count() >= seat_limit(ws)
            {
                return Err(Error::conflict(
                    "The workspace ordinary seat limit has been reached.",
                ));
            }
            ws.people[i].role = role;
        }
    }
    Ok(json!(true))
}

fn approval_index(ws: &Workspace, actor: &Person, id: &str, revision: i32) -> Result<usize> {
    let i = index(&ws.approvals, |approval| {
        approval.id == id && (actor.role == Role::Owner || ws.can_review(actor, approval))
    })?;
    let approval = &ws.approvals[i];
    allow(ws.can_review(actor, approval))?;
    if approval.status != "Pending" || approval.revision != revision {
        return Err(Error::conflict(
            "This draft changed or was reviewed already. Reopen the latest version.",
        ));
    }
    Ok(i)
}

async fn review(
    tx: &mut Transaction<'_, Postgres>,
    ws: &mut Workspace,
    actor: &Person,
    approval_id: &str,
    revision: i32,
    approve: bool,
) -> Result<()> {
    let i = approval_index(ws, actor, approval_id, revision)?;
    let approval = &ws.approvals[i];
    let j = index(&ws.runs, |run| {
        run.id == approval.run_id && run.status == "Needs review"
    })?;
    let run = &ws.runs[j];
    let capture = approval.kind == ApprovalKind::CaptureEmail;
    if approve
        && !capture
        && (run.cited_source_ids.iter().any(|id| {
            !ws.agent(&approval.agent_id)
                .is_some_and(|a| a.current().source_ids.contains(id))
                || !ws
                    .sources
                    .iter()
                    .any(|s| s.id == *id && s.status == "Ready" && ws.can_source(actor, s))
        }))
    {
        return Err(Error::conflict(
            "Source access changed. Request a new review.",
        ));
    }
    let receipt = if approve && capture {
        let agent = ws.agent(&approval.agent_id).ok_or_else(Error::missing)?;
        let config = agent.current();
        let connection = ws
            .mailbox(config)
            .filter(|link| link.id == approval.connection_id && link.account == approval.sender);
        if agent.state != "Active" || !config.allow_draft || connection.is_none() {
            return Err(Error::conflict(
                "Resume the agent and verify the original capture mailbox before approving.",
            ));
        }
        if run
            .cited_source_ids
            .iter()
            .chain(approval.citations.iter().map(|c| &c.source_id))
            .any(|id| {
                !config.source_ids.contains(id)
                    || !ws
                        .sources
                        .iter()
                        .any(|source| source.id == *id && source.status == "Ready")
            })
        {
            return Err(Error::conflict(
                "A source used in this draft was removed. Decline it and prepare a new draft.",
            ));
        }
        email(&approval.recipient, true)?;
        email(&approval.sender, true)?;
        let sent = ws.sent_today();
        if ws.suppression.contains(&approval.recipient)
            || sent.iter().any(|item| item.recipient == approval.recipient)
            || sent.iter().filter(|item| item.agent_id == agent.id).count() as i64
                >= config.daily_replies
        {
            return Err(Error::conflict(
                "The action is suppressed or has reached its recipient or daily limit.",
            ));
        }
        if !ws.current_period(&now())
            || run.hold != 10
            || ws.available() < 0
            || run.charge.total() + run.hold > config.per_run
            || ws.exposure(&agent.id) > config.monthly
        {
            return Err(Error::conflict(
                "The Credit reservation is no longer valid under the current limits.",
            ));
        }
        let receipt = format!("CAPTURE-{}", id());
        sqlx::query("INSERT INTO capture_outbox(workspace,approval,revision,receipt,sender,recipient,subject,body,actor) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(&ws.id).bind(&approval.id).bind(revision).bind(&receipt).bind(&approval.sender).bind(&approval.recipient)
            .bind(&approval.subject).bind(&approval.body).bind(&actor.id).execute(&mut **tx).await?;
        Some(receipt)
    } else {
        None
    };
    let approval = &mut ws.approvals[i];
    approval.status = if approve { "Approved" } else { "Declined" }.into();
    approval.reviewed_by = Some(actor.id.clone());
    approval.reviewed_at = Some(now());
    approval.receipt = receipt;
    let run = &mut ws.runs[j];
    if approve && capture {
        run.charge = Charge::new(run.charge.llm, run.charge.tools + run.hold);
    }
    run.hold = 0;
    run.status = if approve { "Completed" } else { "Declined" }.into();
    run.note = if !capture {
        if approve {
            "Review approved."
        } else {
            "Review declined."
        }
    } else if approve {
        "Saved exactly one local capture receipt. No external email was sent."
    } else {
        "Draft declined. The send reservation was released."
    }
    .into();
    db::journal(tx, &ws.id, run).await?;
    Ok(())
}
