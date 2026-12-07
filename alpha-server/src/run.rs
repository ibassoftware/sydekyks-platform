use crate::{
    App, auth, db,
    error::{Error, Result},
    model::*,
    provider, work,
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Input {
    pub agent_id: String,
    pub request_id: String,
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub sample: bool,
    #[serde(default)]
    pub external: bool,
    #[serde(default)]
    pub shared: bool,
    pub recipient: Option<String>,
    pub event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_session: Option<String>,
}

#[path = "analysis_run.rs"]
mod analysis;

struct Attempt {
    actor: Person,
    run_id: String,
    config: AgentConfig,
    quote: Charge,
    transport: provider::Transport,
    prompt: String,
    sample_response: String,
    draft_action: Option<DraftAction>,
    prep_tools: i64,
}

struct DraftAction {
    connection: Connection,
    recipient: String,
    reviewers: Vec<String>,
}

pub async fn request(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = auth::account(&app, &headers).await?;
    db::membership(&app.pool, &workspace, account).await?;
    if !matches!(input.kind.as_str(), "Chat" | "Manual") {
        return Err(Error::bad(
            "Use the signed event endpoint for incoming mail.",
        ));
    }
    execute(&app, &workspace, Some(account), None, None, input).await
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailEvent {
    event_id: String,
    text: String,
    recipient: String,
}

pub async fn capture(
    State(app): State<App>,
    Path((workspace, agent)): Path<(String, String)>,
    headers: HeaderMap,
    Json(event): Json<MailEvent>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = auth::account(&app, &headers).await?;
    db::membership(&app.pool, &workspace, account).await?;
    let mut tx = app.pool.begin().await?;
    let (ws, _) = db::load(&mut tx, &workspace, false).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    let agent_record = ws.agent(&agent).ok_or_else(Error::missing)?;
    work::allow(agent_record.can_edit(&actor))?;
    let connection = ws
        .mailbox(agent_record.current())
        .ok_or_else(Error::missing)?
        .id
        .clone();
    drop(tx);
    let data = serde_json::to_vec(&event)?;
    let timestamp = Utc::now().timestamp();
    let signature = event_mac(&app, timestamp, &workspace, &connection, &agent, &data)
        .finalize()
        .into_bytes();
    verify_event(
        &app,
        timestamp,
        &workspace,
        &connection,
        &agent,
        &data,
        &signature,
    )?;
    execute(
        &app,
        &workspace,
        Some(account),
        Some(&connection),
        None,
        event_input(agent, event),
    )
    .await
}

pub async fn signed_event(
    State(app): State<App>,
    Path((workspace, connection, agent)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>> {
    let signed = || {
        let timestamp = headers
            .get("x-sydekyks-timestamp")?
            .to_str()
            .ok()?
            .parse::<i64>()
            .ok()?;
        let signature = hex::decode(headers.get("x-sydekyks-signature")?.to_str().ok()?).ok()?;
        Some((timestamp, signature))
    };
    let (timestamp, signature) = signed().ok_or_else(Error::unauthorized)?;
    verify_event(
        &app,
        timestamp,
        &workspace,
        &connection,
        &agent,
        &body,
        &signature,
    )?;
    let event: MailEvent = serde_json::from_slice(&body)?;
    // The external entry point returns an event ID and processing status only.
    let result = execute(
        &app,
        &workspace,
        None,
        Some(&connection),
        None,
        event_input(agent, event),
    )
    .await?;
    Ok(Json(
        json!({"runId":result["result"]["run"]["id"],"status":result["result"]["run"]["status"],"duplicate":result["result"]["duplicate"]}),
    ))
}

fn event_input(agent: String, event: MailEvent) -> Input {
    Input {
        agent_id: agent,
        request_id: event.event_id.clone(),
        kind: "Incoming email".into(),
        text: event.text,
        sample: false,
        external: true,
        shared: true,
        recipient: Some(event.recipient),
        event_id: Some(event.event_id),
        attachment_ids: vec![],
        chat_session: None,
    }
}

fn event_mac(
    app: &App,
    timestamp: i64,
    workspace: &str,
    connection: &str,
    agent: &str,
    body: &[u8],
) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&app.event_key).expect("HMAC supports this key length");
    mac.update(
        format!("sydekyks-capture-v1\n{timestamp}\n{workspace}\n{connection}\n{agent}\n")
            .as_bytes(),
    );
    mac.update(body);
    mac
}

fn verify_event(
    app: &App,
    timestamp: i64,
    workspace: &str,
    connection: &str,
    agent: &str,
    body: &[u8],
    signature: &[u8],
) -> Result<()> {
    let valid_id = |id: &str| {
        !id.is_empty()
            && id.len() <= 100
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if Utc::now().timestamp().abs_diff(timestamp) > 300
        || body.len() > 12_000
        || ![workspace, connection, agent].iter().all(|id| valid_id(id))
    {
        return Err(Error::unauthorized());
    }
    event_mac(app, timestamp, workspace, connection, agent, body)
        .verify_slice(signature)
        .map_err(|_| Error::unauthorized())
}

fn compact(value: &str, length: usize) -> String {
    value.chars().take(length).collect()
}

fn make_prompt(
    ws: &Workspace,
    actor: &Person,
    agent: &Agent,
    config: &AgentConfig,
    input: &Input,
) -> (String, String) {
    let mut prompt = format!(
        "Agent job: {}\nInstructions: {}\n",
        config.job, config.instructions
    );
    if input.external {
        prompt.push_str(
            "Write the exact body for a human-reviewed reply. No markdown fence or subject line.\n",
        );
    }
    let decisions = if input.kind == "Chat" {
        let history = ws.agent_history(&agent.id, &actor.id);
        for turn in &history[history.len().saturating_sub(20)..] {
            prompt.push_str(&format!(
                "Previous {}: {}\n",
                turn.author,
                compact(&turn.text, 1200)
            ));
        }
        let decisions = crate::review_requests::chat_decisions(ws, agent, actor);
        prompt.push_str(&decisions);
        decisions
    } else {
        String::new()
    };
    prompt.push_str(&format!("User task:\n{}", input.text));
    (prompt, decisions)
}

fn fixture_response(config: &AgentConfig, input: &Input) -> String {
    if input.external {
        format!(
            "Hello,\n\nThanks for your inquiry about {}. Could you share your timing and team size so we can suggest a next step?\n\nBest,\n{}",
            compact(&input.text, 90),
            config.name
        )
    } else {
        format!(
            "For “{}”, start by applying your instructions: {}",
            compact(&input.text, 150),
            compact(&config.instructions, 250)
        )
    }
}

async fn response(
    app: &App,
    tx: &mut Transaction<'_, Postgres>,
    ws: &mut Workspace,
    actor: Person,
    revision: i64,
    run_id: &str,
    duplicate: bool,
) -> Result<Json<Value>> {
    work::decorate(app, tx, ws).await?;
    let view = db::view(ws, actor, revision);
    let run = view
        .tenant
        .runs
        .iter()
        .find(|run| run.id == run_id)
        .ok_or_else(Error::missing)?;
    let result = json!({"run":run,"message":if duplicate {"This request already has a run. Open its existing receipt."} else {&run.note},"duplicate":duplicate});
    Ok(Json(json!({"result":result,"view":view})))
}

pub async fn scheduled(app: &App, due: &crate::schedules::Due) -> Result<Json<Value>> {
    let slot = format!("{}-{}", due.revision, due.next_at.timestamp_micros());
    let input = Input {
        agent_id: due.agent.clone(),
        request_id: slot.clone(),
        kind: "Scheduled".into(),
        text: due
            .task
            .as_deref()
            .unwrap_or("Carry out the published job instructions for this scheduled run.")
            .to_owned(),
        sample: false,
        external: false,
        shared: false,
        recipient: None,
        event_id: Some(slot),
        attachment_ids: vec![],
        chat_session: None,
    };
    execute(
        app,
        &due.workspace,
        Some(due.owner_account),
        None,
        Some(due),
        input,
    )
    .await
}
async fn execute(
    app: &App,
    workspace: &str,
    account: Option<Uuid>,
    event_connection: Option<&str>,
    schedule: Option<&crate::schedules::Due>,
    mut input: Input,
) -> Result<Json<Value>> {
    input.request_id = work::limited(&input.request_id, 100, false)?;
    input.text = work::limited(&input.text, 8_000, false)?;
    if input.kind == "Chat" && (input.external || input.sample || input.shared) {
        return Err(Error::bad(
            "Use a private chat request without sample, sharing, or external delivery flags.",
        ));
    }
    let mut tx = app.pool.begin().await?;
    let (mut ws, revision) = db::load(&mut tx, workspace, true).await?;
    let actor = if let Some(account) = account {
        db::actor(&mut tx, &ws, account).await?
    } else {
        ws.people
            .iter()
            .find(|person| person.role == Role::Owner && !person.invited)
            .cloned()
            .ok_or_else(Error::missing)?
    };
    let agent = ws
        .agent(&input.agent_id)
        .ok_or_else(Error::missing)?
        .clone();
    work::allow(
        agent.can_chat(&actor)
            && (!input.sample || agent.can_edit(&actor))
            && (event_connection.is_none() || agent.can_edit(&actor)),
    )?;
    if let Some(due) = schedule {
        work::allow(agent.can_edit(&actor))?;
        due.active(&mut tx).await?;
    }
    let subject = if schedule.is_some() {
        format!("schedule:{}", input.agent_id)
    } else if let Some(link) = event_connection {
        format!("capture:{link}:{}", input.agent_id)
    } else {
        format!("person:{}", actor.id)
    };
    let payload_hash = Sha256::digest(serde_json::to_vec(&input)?).to_vec();
    if let Some((existing, previous)) = sqlx::query_as::<_,(Option<String>,Vec<u8>)>(
        "SELECT run_id,payload_hash FROM requests WHERE workspace=$1 AND subject=$2 AND request_id=$3")
        .bind(workspace).bind(&subject).bind(&input.request_id).fetch_optional(&mut *tx).await? {
        if previous != payload_hash { return Err(Error::conflict("This request ID already belongs to a different payload.")); }
        return response(app,&mut tx,&mut ws,actor,revision,existing.as_deref().ok_or_else(Error::missing)?,true).await;
    }
    if input.kind == "Chat"
        && input.chat_session.as_ref().is_some_and(|epoch| {
            epoch
                != ws
                    .chat_sessions
                    .get(&chat_key(&agent.id, &actor.id))
                    .map(String::as_str)
                    .unwrap_or("")
        })
    {
        return Err(Error::conflict(
            "This chat was cleared. Refresh it before sending.",
        ));
    }
    if (!input.sample && agent.state != "Active") || (input.sample && input.external) {
        return Err(Error::conflict(
            "Publish or resume the agent before running it.",
        ));
    }
    let slots = app
        .run_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::unavailable("The alpha is busy. Try again shortly."))?;
    let attachments = if input.attachment_ids.is_empty() {
        vec![]
    } else {
        if input.kind != "Chat" {
            return Err(Error::bad("Attach files to a private chat message."));
        }
        crate::analysis_files::selected_uploads(
            &mut tx,
            workspace,
            &actor.id,
            &agent.id,
            &input.attachment_ids,
        )
        .await?
    };
    let config = if input.sample {
        agent.draft.clone()
    } else {
        agent.current().clone()
    };
    if let Some(link) = event_connection
        && (!agent.trigger.enabled || config.connection_id != link || ws.mailbox(&config).is_none())
    {
        return Err(Error::missing());
    }

    let use_published_job = schedule.is_some_and(|due| due.task.is_none());
    let (prompt, decisions) = make_prompt(&ws, &actor, &agent, &config, &input);
    let sample_response = fixture_response(&config, &input);
    let resolved = provider::resolve(app, &mut tx, workspace, config.provider).await;
    let mut blocked = resolved.as_ref().err().map(|error| error.1.clone());
    let mut draft_action = None;
    if input.external {
        let recipient = work::email(input.recipient.as_deref().unwrap_or(""), true)?;
        let reviewers = config
            .reviewer_ids
            .iter()
            .filter(|id| {
                ws.people.iter().any(|person| {
                    person.id == **id && !person.invited && person.role != Role::Partner
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        let sent = ws.sent_today();
        if !config.allow_draft || ws.mailbox(&config).is_none() || reviewers.is_empty() {
            blocked =
                Some("Connect the capture mailbox, enable drafting and assign a reviewer.".into());
        } else if ws.suppression.contains(&recipient)
            || sent.iter().any(|approval| approval.recipient == recipient)
            || sent
                .iter()
                .filter(|approval| approval.agent_id == agent.id)
                .count() as i64
                >= config.daily_replies
        {
            blocked = Some(
                "This action is suppressed or has reached its recipient or daily limit.".into(),
            );
        } else if let Some(connection) = ws.mailbox(&config) {
            draft_action = Some(DraftAction {
                connection: connection.clone(),
                recipient,
                reviewers,
            });
        }
    }
    let private_analysis = schedule.is_none()
        && !input.shared
        && !input.sample
        && !input.external
        && !app.config.composio_key.trim().is_empty()
        && resolved
            .as_ref()
            .is_ok_and(|t| !matches!(t, provider::Transport::Test));
    let prep_tools = if input.external {
        if event_connection.is_some() { 6 } else { 4 }
    } else if !private_analysis
        && !input.sample
        && input.kind == "Manual"
        && ws
            .connections
            .iter()
            .any(|link| link.id == config.connection_id && link.status == "Connected")
    {
        6
    } else {
        0
    };
    if !attachments.is_empty() && !private_analysis && blocked.is_none() {
        blocked = Some(
            "File analysis requires a connected remote analysis service and live model.".into(),
        );
    }
    let delivery_hold = if input.external { 10 } else { 0 };
    let estimate = resolved.as_ref().ok().and_then(|transport| {
        provider::estimate(transport, config.provider, &prompt, input.kind == "Chat")
    });
    if estimate.is_none() && blocked.is_none() {
        blocked = Some("The managed rate window is unavailable.".into());
    }
    let quote = Charge::new(estimate.unwrap_or(0), prep_tools + delivery_hold);
    if blocked.is_none() {
        blocked = if !ws.current_period(&now()) {
            Some(
                "This workspace needs manual funding for a new period. No Credits were charged."
                    .into(),
            )
        } else if quote.total() > config.per_run {
            Some("The estimate exceeds the agent’s per-run limit.".into())
        } else if ws.exposure(&agent.id) + quote.total() > config.monthly {
            Some("The estimate exceeds the agent’s monthly limit.".into())
        } else if quote.total() > ws.available() {
            Some("Insufficient balance. Ask the workspace owner to request funding. No Credits were charged.".into())
        } else {
            None
        };
    }
    let run_id = id();
    let native_tools = !input.sample
        && !input.external
        && matches!(input.kind.as_str(), "Chat" | "Scheduled" | "Manual")
        && resolved
            .as_ref()
            .is_ok_and(|t| !matches!(t, provider::Transport::Test));
    let context = (private_analysis || native_tools)
        .then(|| analysis::context(&ws, &actor, &input, &decisions));
    let transport_label = resolved
        .as_ref()
        .map(|transport| transport.label())
        .unwrap_or("Unavailable before dispatch");
    let run = Run {
        id: run_id.clone(),
        agent_id: agent.id.clone(),
        version: if input.sample {
            0
        } else {
            agent.current_version
        },
        title: if input.sample {
            "Agent sample test".into()
        } else if use_published_job {
            compact(&config.job, 100)
        } else {
            compact(&input.text, 100)
        },
        kind: input.kind.clone(),
        at: now(),
        by: actor.id.clone(),
        status: if blocked.is_some() {
            "Blocked".into()
        } else {
            "Running".into()
        },
        provider: config.provider,
        quote: quote.clone(),
        charge: Charge::default(),
        hold: if blocked.is_some() { 0 } else { quote.total() },
        note: blocked
            .clone()
            .unwrap_or_else(|| "Admission confirmed. Awaiting a provider receipt.".into()),
        event_id: input.event_id.clone(),
        approval_id: None,
        mission_report: None,
        shared: input.shared,
        transport: transport_label.into(),
        model_usage: None,
        private_analysis,
        analysis_steps: vec![],
        cited_source_ids: vec![],
    };
    sqlx::query("INSERT INTO requests(workspace,subject,request_id,payload_hash,run_id) VALUES ($1,$2,$3,$4,$5)")
        .bind(workspace).bind(subject).bind(&input.request_id).bind(payload_hash).bind(&run_id).execute(&mut *tx).await?;
    if event_connection.is_some()
        && let Some(agent) = ws
            .agent_list
            .iter_mut()
            .find(|agent| agent.id == input.agent_id)
    {
        agent.trigger.last_event = Some(run.at.clone());
    }
    if input.kind == "Chat" {
        let thread = ws.chats.entry(chat_key(&agent.id, &actor.id)).or_default();
        thread.push(Message {
            id: id(),
            author: "person".into(),
            text: input.text.clone(),
            person_id: Some(actor.id.clone()),
            citations: vec![],
            run_id: None,
            request_id: Some(input.request_id.clone()),
            attachments,
        });
        if let Some(note) = blocked {
            thread.push(Message {
                id: id(),
                author: "agent".into(),
                text: note,
                person_id: None,
                citations: vec![],
                run_id: Some(run_id.clone()),
                request_id: Some(input.request_id.clone()),
                attachments: vec![],
            });
        }
    }
    db::journal(&mut tx, workspace, &run).await?;
    let did_block = run.status == "Blocked";
    ws.runs.insert(0, run);
    let revision = db::save(&mut tx, &ws).await?;
    if did_block {
        let out = response(app, &mut tx, &mut ws, actor, revision, &run_id, false).await?;
        tx.commit().await?;
        return Ok(out);
    }
    tx.commit().await?;

    let attempt = Attempt {
        actor,
        run_id,
        config,
        quote,
        transport: resolved?,
        prompt,
        sample_response,
        draft_action,
        prep_tools,
    };
    let app = app.clone();
    let workspace = workspace.to_owned();
    // Finish accounting even if the browser closes after dispatch starts.
    tokio::spawn(async move {
        let _slots = slots;
        if let (Some(context), Some(account)) = (context, account) {
            return analysis::run(&app, &workspace, account, input, attempt, context).await;
        }
        settle(&app, &workspace, account, input, attempt).await
    })
    .await
    .map_err(|_| Error::unavailable("The provider outcome needs review."))?
}

async fn settle(
    app: &App,
    workspace: &str,
    account: Option<Uuid>,
    input: Input,
    attempt: Attempt,
) -> Result<Json<Value>> {
    let reply = provider::complete(
        app,
        &attempt.transport,
        &attempt.prompt,
        &attempt.sample_response,
        if input.external {
            provider::ReplyStyle::ExternalDraft
        } else {
            provider::ReplyStyle::Chat
        },
    )
    .await;
    let mut tx = app.pool.begin().await?;
    let (mut ws, _) = db::load(&mut tx, workspace, true).await?;
    let i = ws
        .runs
        .iter()
        .position(|run| run.id == attempt.run_id)
        .ok_or_else(Error::missing)?;
    if ws.runs[i].status != "Running" {
        return Err(Error::conflict(
            "This run is no longer awaiting a provider receipt.",
        ));
    }
    let terminal_before_usage = match reply {
        Err(provider::DispatchError::Undispatched) => Some(
            "The configured provider was unavailable before dispatch. No Credits were charged.",
        ),
        Err(provider::DispatchError::OpenAiUnauthorized) => {
            if let provider::Transport::OpenAi(original) = &attempt.transport
                && let Ok(provider::Transport::OpenAi(current)) =
                    provider::resolve(app, &mut tx, workspace, Provider::Openai).await
                && original == &current
            {
                sqlx::query("UPDATE provider_links SET status='invalid' WHERE workspace=$1")
                    .bind(workspace)
                    .execute(&mut *tx)
                    .await?;
                ws.provider_links
                    .insert("openai".into(), "Needs reconnect".into());
            }
            Some(
                "OpenAI rejected the workspace key. Reconnect this provider. No Credits were charged.",
            )
        }
        _ => None,
    };
    let llm = match (&reply, &attempt.transport, attempt.config.provider) {
        (Ok(_), provider::Transport::Test, Provider::Managed) => (attempt.quote.llm - 6).max(0),
        (Ok(reply), provider::Transport::DeepSeek(_), _) => {
            reply.managed_units.unwrap_or(i64::MAX - 1_000)
        }
        _ => 0,
    };
    let limited = reply.as_ref().is_ok_and(|r| r.output_limited);
    let hold = if !limited && attempt.draft_action.is_some() {
        10
    } else {
        0
    };
    let applied = Charge::new(llm, attempt.prep_tools);
    let chat_text;
    if let Ok(reply) = reply
        && applied.total() + hold <= attempt.quote.total()
    {
        if let Some(action) = attempt.draft_action
            && !limited
        {
            let approval_id = id();
            ws.approvals.insert(
                0,
                Approval {
                    kind: ApprovalKind::CaptureEmail,
                    can_review: None,
                    id: approval_id.clone(),
                    run_id: attempt.run_id.clone(),
                    agent_id: input.agent_id.clone(),
                    connection_id: action.connection.id,
                    recipient: action.recipient,
                    sender: action.connection.account,
                    subject: format!("Re: {}", compact(&input.text, 82)),
                    body: compact(&reply.text, 5_000),
                    context: compact(&input.text, 2_000),
                    citations: vec![],
                    reviewers: action.reviewers,
                    status: "Pending".into(),
                    revision: 1,
                    reviewed_by: None,
                    reviewed_at: None,
                    receipt: None,
                },
            );
            ws.runs[i].approval_id = Some(approval_id);
        }
        let run = &mut ws.runs[i];
        run.status = if limited {
            "Failed"
        } else if run.approval_id.is_some() {
            "Needs review"
        } else {
            "Completed"
        }
        .into();
        run.charge = applied;
        run.hold = hold;
        run.model_usage = reply.usage;
        chat_text = if limited {
            provider::OUTPUT_LIMIT_NOTICE.into()
        } else {
            compact(&reply.text, 5_000)
        };
        run.note = if run.approval_id.is_some() {
            "Draft added to Approvals. A send reservation remains committed.".into()
        } else {
            chat_text.clone()
        };
    } else {
        let run = &mut ws.runs[i];
        if let Some(note) = terminal_before_usage {
            run.status = "Blocked".into();
            run.hold = 0;
            run.note = note.into();
        } else {
            run.status = "Uncertain".into();
            run.note = "The provider outcome or usage could not be verified. The reservation stays committed for operator review.".into();
        }
        chat_text = run.note.clone();
    }
    if input.kind == "Chat" {
        ws.chats
            .entry(chat_key(&input.agent_id, &attempt.actor.id))
            .or_default()
            .push(Message {
                id: id(),
                author: "agent".into(),
                text: chat_text,
                person_id: None,
                citations: vec![],
                run_id: Some(attempt.run_id.clone()),
                request_id: Some(input.request_id.clone()),
                attachments: vec![],
            });
    }
    db::journal(&mut tx, workspace, &ws.runs[i]).await?;
    let revision = db::save(&mut tx, &ws).await?;
    let actor = if let Some(account) = account {
        db::actor(&mut tx, &ws, account).await
    } else {
        Ok(attempt.actor)
    };
    match actor {
        Ok(actor) => {
            let view = response(
                app,
                &mut tx,
                &mut ws,
                actor,
                revision,
                &attempt.run_id,
                false,
            )
            .await;
            tx.commit().await?;
            view
        }
        Err(error) => {
            tx.commit().await?;
            Err(error)
        }
    }
}

pub async fn recover(app: &App, cutoff: chrono::DateTime<Utc>) -> Result<()> {
    let workspaces: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM workspaces WHERE data->'runs' @> '[{\"status\":\"Running\"}]'",
    )
    .fetch_all(&app.pool)
    .await?;
    for workspace in workspaces {
        let mut tx = app.pool.begin().await?;
        let (mut ws, _) = db::load(&mut tx, &workspace, true).await?;
        let mut recovered = false;
        for run in &mut ws.runs {
            if run.status == "Running"
                && run
                    .analysis_steps
                    .last()
                    .map_or(run.at.as_str(), |step| step.started_at.as_str())
                    .parse::<chrono::DateTime<Utc>>()
                    .is_ok_and(|at| at < cutoff)
            {
                run.status = "Uncertain".into();
                run.note="The server restarted or lost the provider receipt. The reservation remains committed.".into();
                db::journal(&mut tx, &workspace, run).await?;
                if run.kind == "Chat" {
                    let thread = ws
                        .chats
                        .entry(chat_key(&run.agent_id, &run.by))
                        .or_default();
                    if !thread.iter().any(|m| m.run_id.as_ref() == Some(&run.id)) {
                        let request_id = sqlx::query_scalar(
                            "SELECT request_id FROM requests WHERE workspace=$1 AND subject=$2 AND run_id=$3"
                        ).bind(&workspace).bind(format!("person:{}", run.by)).bind(&run.id)
                            .fetch_optional(&mut *tx).await?;
                        thread.push(Message {
                            id: id(),
                            author: "agent".into(),
                            text: run.note.clone(),
                            person_id: None,
                            citations: vec![],
                            run_id: Some(run.id.clone()),
                            request_id,
                            attachments: run.generated_files(),
                        });
                    }
                }
                recovered = true;
            }
        }
        if recovered {
            db::save(&mut tx, &ws).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}
