use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

pub fn id() -> String {
    Uuid::new_v4().to_string()
}
pub fn now() -> String {
    Utc::now().to_rfc3339()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub workspace_email: String,
    pub timezone: String,
    pub people: Vec<Person>,
    pub agent_list: Vec<Agent>,
    pub sources: Vec<Source>,
    pub connections: Vec<Connection>,
    pub approvals: Vec<Approval>,
    pub runs: Vec<Run>,
    pub chats: BTreeMap<String, Vec<Message>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub chat_sessions: BTreeMap<String, String>,
    pub provider_default: Provider,
    pub provider_links: BTreeMap<String, String>,
    pub notifications: BTreeMap<String, Notifications>,
    pub plan: String,
    pub funded: i64,
    pub opening_charges: Charge,
    pub period_start: String,
    pub period_end: String,
    pub billing_requests: Vec<BillingRequest>,
    pub suppression: Vec<String>,
    #[serde(default)]
    pub managed_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_ai_mode: Option<String>,
    #[serde(default)]
    pub composio_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composio_status: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    pub name: String,
    pub email: String,
    pub role: Role,
    pub color: String,
    #[serde(default)]
    pub invited: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Role {
    Owner,
    Builder,
    Member,
    Partner,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Managed,
    Openai,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_portrait: Option<uuid::Uuid>,
    pub draft: AgentConfig,
    pub current_version: i32,
    pub versions: Vec<Version>,
    pub trigger: Trigger,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_app_reads: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    pub name: String,
    pub job: String,
    pub instructions: String,
    pub template: String,
    pub art: String,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub catalog_selections: Vec<CatalogSelection>,
    pub connection_id: String,
    pub allow_draft: bool,
    pub chat_ids: Vec<String>,
    pub reviewer_ids: Vec<String>,
    pub per_run: i64,
    pub monthly: i64,
    pub daily_replies: i64,
    pub provider: Provider,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogSelection {
    pub toolkit: String,
    pub kind: String,
    pub slug: String,
    pub name: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Version {
    pub number: i32,
    pub at: String,
    pub config: AgentConfig,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trigger {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_event: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub reference: String,
    pub passage: String,
    pub updated: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_by: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub id: String,
    pub app: String,
    pub account: String,
    pub status: String,
    pub checked_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub author: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person_id: Option<String>,
    #[serde(default)]
    pub citations: Vec<Citation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ChatAttachment>,
}

#[derive(Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChatAttachment {
    pub id: Uuid,
    pub name: String,
    pub size: i64,
    pub kind: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Citation {
    pub source_id: String,
    pub excerpt: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalKind {
    #[default]
    CaptureEmail,
    Decision,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    #[serde(default)]
    pub kind: ApprovalKind,
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub can_review: Option<bool>,
    pub id: String,
    pub run_id: String,
    pub agent_id: String,
    pub connection_id: String,
    pub recipient: String,
    pub sender: String,
    pub subject: String,
    pub body: String,
    pub context: String,
    #[serde(default)]
    pub citations: Vec<Citation>,
    pub reviewers: Vec<String>,
    pub status: String,
    pub revision: i32,
    pub reviewed_by: Option<String>,
    pub reviewed_at: Option<String>,
    pub receipt: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Charge {
    pub llm: i64,
    pub tools: i64,
    pub execution: i64,
}

impl Charge {
    pub fn new(llm: i64, tools: i64) -> Self {
        Self {
            llm,
            tools,
            execution: i64::from(llm == 0 && tools == 0),
        }
    }
    pub fn total(&self) -> i64 {
        self.llm + self.tools + self.execution
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisStep {
    pub tool: String,
    pub status: String,
    pub started_at: String,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_ids: Vec<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_file: Option<ChatAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ModelUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplier_microusd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_price: Option<crate::meter::SandboxPrice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_price: Option<crate::meter::SandboxPrice>,
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub model_credits: Option<f64>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub agent_id: String,
    pub version: i32,
    pub title: String,
    pub kind: String,
    pub at: String,
    pub by: String,
    pub status: String,
    pub provider: Provider,
    pub quote: Charge,
    pub charge: Charge,
    pub hold: i64,
    pub note: String,
    pub event_id: Option<String>,
    pub approval_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_report: Option<crate::mission_reports::MissionReport>,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_usage: Option<ModelUsage>,
    #[serde(default)]
    pub private_analysis: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analysis_steps: Vec<AnalysisStep>,
    #[serde(default)]
    pub cited_source_ids: Vec<String>,
}

impl Run {
    pub fn generated_files(&self) -> Vec<ChatAttachment> {
        self.analysis_steps
            .iter()
            .filter_map(|s| s.result_file.clone())
            .collect()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<crate::meter::PricingReceipt>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lower_applicable_rate: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Notifications {
    pub approvals: bool,
    pub blocked: bool,
    pub digest: bool,
}
impl Default for Notifications {
    fn default() -> Self {
        Self {
            approvals: true,
            blocked: true,
            digest: false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BillingRequest {
    pub id: String,
    pub kind: String,
    pub detail: String,
    pub by: String,
    pub at: String,
}

impl Agent {
    pub fn current(&self) -> &AgentConfig {
        self.versions
            .iter()
            .find(|version| version.number == self.current_version)
            .map(|version| &version.config)
            .unwrap_or(&self.draft)
    }
    pub fn can_chat(&self, person: &Person) -> bool {
        person.role == Role::Owner
            || (person.role != Role::Partner && self.current().chat_ids.contains(&person.id))
    }
    pub fn visible_to(&self, person: &Person) -> bool {
        if person.role == Role::Partner {
            return self.state != "Draft";
        }
        self.can_chat(person)
    }
    pub fn can_edit(&self, person: &Person) -> bool {
        person.role == Role::Owner || (person.role == Role::Builder && self.can_chat(person))
    }
}

impl Person {
    pub fn can_connect(&self) -> bool {
        matches!(self.role, Role::Owner | Role::Partner)
    }
    pub fn can_build(&self) -> bool {
        matches!(self.role, Role::Owner | Role::Builder)
    }
}

impl Workspace {
    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agent_list.iter().find(|agent| agent.id == id)
    }
    pub fn can_review(&self, actor: &Person, approval: &Approval) -> bool {
        actor.role != Role::Partner
            && approval.reviewers.contains(&actor.id)
            && self
                .agent(&approval.agent_id)
                .is_some_and(|agent| agent.current().reviewer_ids.contains(&actor.id))
    }
    // Keep retired source material out of every model context, including follow-ups
    // to historical runs whose response did not contain a visible citation marker.
    pub fn agent_history(&self, agent: &str, person: &str) -> Vec<&Message> {
        let Some(thread) = self.chats.get(&chat_key(agent, person)) else {
            return vec![];
        };
        let excluded: HashSet<_> = self
            .runs
            .iter()
            .filter(|run| run.agent_id == agent && !run.cited_source_ids.is_empty())
            .map(|run| run.id.as_str())
            .chain(
                thread
                    .iter()
                    .filter(|turn| !turn.citations.is_empty())
                    .filter_map(|turn| turn.run_id.as_deref()),
            )
            .collect();
        thread
            .iter()
            .filter(|turn| {
                turn.citations.is_empty()
                    && turn
                        .run_id
                        .as_deref()
                        .is_none_or(|id| !excluded.contains(id))
            })
            .collect()
    }
    pub fn can_source(&self, actor: &Person, source: &Source) -> bool {
        actor.role == Role::Owner
            || (actor.role == Role::Builder && source.added_by.as_ref() == Some(&actor.id))
            || self.agent_list.iter().any(|agent| {
                agent.can_chat(actor) && agent.current().source_ids.contains(&source.id)
            })
            || self.approvals.iter().any(|approval| {
                self.can_review(actor, approval)
                    && approval
                        .citations
                        .iter()
                        .any(|citation| citation.source_id == source.id)
                    && self
                        .agent(&approval.agent_id)
                        .is_some_and(|agent| agent.current().source_ids.contains(&source.id))
            })
    }
    pub fn can_run_read(&self, actor: &Person, run: &Run) -> bool {
        if !run.shared
            && run.by != actor.id
            && (run.kind == "Chat" || run.private_analysis || !run.analysis_steps.is_empty())
        {
            return false;
        }
        actor.role == Role::Owner
            || self
                .approvals
                .iter()
                .any(|approval| approval.run_id == run.id && self.can_review(actor, approval))
            || self.agent(&run.agent_id).is_some_and(|agent| {
                (agent.can_chat(actor) || actor.role == Role::Partner)
                    && (actor.role == Role::Builder || run.by == actor.id || run.shared)
            })
    }
    pub fn current_period(&self, at: &str) -> bool {
        let parse = |s: &str| {
            DateTime::parse_from_rfc3339(s)
                .map(|date| date.with_timezone(&Utc))
                .ok()
        };
        matches!((parse(&self.period_start), parse(&self.period_end), parse(at)), (Some(start), Some(end), Some(date)) if start <= date && date < end)
    }
    pub fn ledger(&self) -> (Charge, i64) {
        self.runs.iter().fold(
            (self.opening_charges.clone(), 0),
            |(mut used, hold), run| {
                if self.current_period(&run.at) {
                    used.llm += run.charge.llm;
                    used.tools += run.charge.tools;
                    used.execution += run.charge.execution;
                }
                (used, hold + run.hold)
            },
        )
    }
    pub fn available(&self) -> i64 {
        let (used, held) = self.ledger();
        self.funded - used.total() - held
    }
    pub fn exposure(&self, agent: &str) -> i64 {
        self.runs
            .iter()
            .filter(|run| run.agent_id == agent)
            .map(|run| {
                if self.current_period(&run.at) {
                    run.charge.total() + run.hold
                } else {
                    run.hold
                }
            })
            .sum()
    }
    pub fn mailbox(&self, config: &AgentConfig) -> Option<&Connection> {
        self.connections.iter().find(|link| {
            link.id == config.connection_id && link.app == "Gmail" && link.status == "Connected"
        })
    }
    pub fn sent_today(&self) -> Vec<&Approval> {
        let tz: chrono_tz::Tz = self.timezone.parse().unwrap_or(chrono_tz::UTC);
        let today = Utc::now().with_timezone(&tz).date_naive();
        self.approvals
            .iter()
            .filter(|approval| {
                approval.kind == ApprovalKind::CaptureEmail
                    && approval.status == "Approved"
                    && approval
                        .reviewed_at
                        .as_ref()
                        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                        .is_some_and(|at| at.with_timezone(&tz).date_naive() == today)
            })
            .collect()
    }
    pub fn rebase_seed_dates(&mut self) {
        let earliest = Utc::now() - Duration::days(7);
        let delta = Utc::now()
            - "2026-11-27T12:00:00Z"
                .parse::<DateTime<Utc>>()
                .expect("date literal");
        self.period_start = earliest.to_rfc3339();
        self.period_end = (earliest + Duration::days(37)).to_rfc3339();
        let shift = |date: &mut String| {
            if let Ok(at) = date.parse::<DateTime<Utc>>() {
                *date = (at + delta).to_rfc3339();
            }
        };
        for run in &mut self.runs {
            shift(&mut run.at);
            run.transport = "Seed fixture".into();
        }
        for agent in &mut self.agent_list {
            for version in &mut agent.versions {
                shift(&mut version.at);
            }
            if let Some(at) = &mut agent.trigger.last_event {
                shift(at);
            }
        }
        for source in &mut self.sources {
            shift(&mut source.updated);
        }
        for link in &mut self.connections {
            if let Some(at) = &mut link.checked_at {
                shift(at);
            }
        }
    }
}

pub fn chat_key(agent: &str, person: &str) -> String {
    format!("{agent}/{person}")
}
