//! Private chat tool loop. Every dispatched step has its own durable reservation and receipt.
use super::*;
use crate::analysis_files::{self, FileInfo};
use crate::meter::SandboxPrice;
use alpha_composio::analysis::{Analysis, MetaResult, PYTHON_GUIDE};
use rig::completion::{
    ToolDefinition,
    message::{Message as ModelMessage, ToolFunction},
};
use std::time::Instant;

#[path = "app_access.rs"]
mod app_access;

const MAX_TOOLS: usize = 6;
const RESULT_LIMIT: usize = 4200;

fn definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "inspect_file".into(),
            description: "Read an uploaded or generated file by its numeric manifest index. Use this to examine a document, workbook sheets, table headers, or a page of records without writing code. Use analyze_python for full calculations or new downloadable files. A PDF with no extractable text requires a searchable copy.".into(),
            parameters: json!({"type":"object","properties":{
                "index":{"type":"integer","minimum":0,"description":"The integer index from the file manifest."},
                "sheet":{"type":"string","description":"Optional workbook sheet name. Defaults to its first sheet."},
                "start":{"type":"integer","minimum":0,"description":"Optional zero-based row or character offset."}
            },"required":["index"],"additionalProperties":false}),
        },
        ToolDefinition {
            name: "analyze_python".into(),
            description: format!(
                "Execute self-contained Python remotely to answer the current task from real files or calculations. {PYTHON_GUIDE}"
            ),
            parameters: json!({"type":"object","properties":{
                "code":{"type":"string","description":"Python to execute. Print a concise result. files[N] ALWAYS refers to the exact numbered manifest entry N, including when reading only one document."},
                "output":{"type":"string","description":"Optional download filename. A .py output saves and runs the Python source. For .xlsx, .csv, .txt or .png use the matching writer."}
            },"required":["code"],"additionalProperties":false}),
        },
        ToolDefinition {
            name: "run_python_file".into(),
            description: "Run a Python file in the remote sandbox and return stdout. Use an existing file index, or supply the source of a new downloadable script. The tool saves the source file.".into(),
            parameters: json!({"type":"object","properties":{
                "index":{"type":"integer","minimum":0,"description":"Manifest index of an existing .py or UTF-8 .txt script."},
                "source":{"type":"string","description":"Contents of a new Python file, executed as its main program."},
                "output":{"type":"string","description":"Optional .py filename for a downloadable copy of the executed source."}
            },"oneOf":[{"required":["index"]},{"required":["source","output"]}],"additionalProperties":false}),
        },
        ToolDefinition {
            name: "discover_tools".into(),
            description: "Discover sandbox capabilities for file analysis and remote Python. Use check_app_access for external apps."
                .into(),
            parameters: json!({"type":"object","properties":{"query":{"type":"string","description":"Generic capability to look for. Omit names, document contents and personal information."}},"required":["query"],"additionalProperties":false}),
        },
    ]
}

fn inspection(args: &Value, files: &[FileInfo]) -> std::result::Result<String, &'static str> {
    let (index, file) = args["index"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| files.get(n).map(|f| (n, f)))
        .ok_or("Choose an existing numeric file index from the manifest.")?;
    let start = args
        .get("start")
        .map_or(Some(0), Value::as_u64)
        .filter(|n| *n <= 2_000_000)
        .ok_or("Choose a row or character offset between 0 and 2000000.")?;
    let path = format!("files[{index}]");
    let ext = file
        .name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "csv" | "tsv" | "xlsx" => {
            let mut script = String::new();
            let sheet = if ext == "xlsx" {
                script.push_str(&format!("print('Sheets:', sheets({path}))\n"));
                match args.get("sheet") {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(s)) if s.len() <= 128 => format!(", {}", json!(s)),
                    _ => return Err("Supply a workbook sheet name."),
                }
            } else {
                String::new()
            };
            script.push_str(&format!("data = rows({path}{sheet})\nprint('Row count:', len(data))\nif data:\n print('Columns:', list(data[0]))\nprint(data[{start}:{}])", start + 15));
            Ok(script)
        }
        "png" => {
            Err("This image can be downloaded. Select a document or table for text inspection.")
        }
        _ => Ok(format!(
            "data = read_text({path})\nprint('Characters:', len(data))\nprint(data[{start}:{}])",
            start + 3200
        )),
    }
}

fn cost(steps: &[AnalysisStep], pending: Option<&SandboxPrice>) -> Option<Charge> {
    let mut model = 0u128;
    let mut tools = match pending {
        Some(price) => price.unit_cost()?,
        None => 0,
    };
    for s in steps {
        if let Some(u) = &s.usage
            && let Some(p) = &u.pricing
        {
            model = model.checked_add(p.unrounded(u)?)?;
        }
        let fee = match s.sandbox_price.as_ref().or(s.app_price.as_ref()) {
            Some(price) if price.executed => price.unit_cost()?,
            Some(_) => 0,
            None => u128::from(s.supplier_microusd.unwrap_or(0)) * 1_000_000,
        };
        tools = tools.checked_add(fee)?;
    }
    let llm = crate::meter::units(model)?;
    let total = crate::meter::units(model.checked_add(tools)?)?;
    Some(Charge {
        llm,
        tools: total - llm,
        execution: 0,
    })
}

fn totals(steps: &[AnalysisStep]) -> Option<ModelUsage> {
    let mut all = steps.iter().filter_map(|s| s.usage.as_ref());
    let mut sum = all.next()?.clone();
    sum.pricing = None;
    for u in all {
        sum.input_tokens += u.input_tokens;
        sum.output_tokens += u.output_tokens;
        sum.reasoning_tokens = sum
            .reasoning_tokens
            .zip(u.reasoning_tokens)
            .map(|(a, b)| a + b);
        sum.lower_applicable_rate |= u.lower_applicable_rate;
        sum.cached_input_tokens = sum
            .cached_input_tokens
            .zip(u.cached_input_tokens)
            .map(|(a, b)| a + b);
        sum.uncached_input_tokens = sum
            .uncached_input_tokens
            .zip(u.uncached_input_tokens)
            .map(|(a, b)| a + b);
    }
    Some(sum)
}

pub(super) struct Context {
    history: String,
    previous_run: Option<chrono::DateTime<Utc>>,
    previous_reply: Option<String>,
    previous_files: Vec<Uuid>,
    previous_names: Vec<String>,
}

// Capture history under the admission lock so simultaneous sends cannot see later requests.
pub(super) fn context(ws: &Workspace, actor: &Person, input: &Input, decisions: &str) -> Context {
    let mut context = Context {
        history: String::new(),
        previous_run: None,
        previous_reply: None,
        previous_files: vec![],
        previous_names: vec![],
    };
    if input.kind == "Chat" {
        let thread = ws.agent_history(&input.agent_id, &actor.id);
        context.previous_reply = thread
            .iter()
            .rev()
            .find(|m| m.author == "agent")
            .and_then(|m| {
                let run = ws.runs.iter().find(|r| Some(&r.id) == m.run_id.as_ref())?;
                matches!(run.status.as_str(), "Completed" | "Needs review").then(|| m.text.clone())
            });
        let previous = thread
            .iter()
            .rev()
            .filter_map(|turn| turn.run_id.as_ref())
            .filter_map(|id| ws.runs.iter().find(|r| r.id == *id))
            .find(|r| {
                r.analysis_steps
                    .iter()
                    .any(|s| s.status == "Completed" && !s.files.is_empty())
            });
        if let Some(run) = previous {
            context.previous_run = run.at.parse().ok();
            for step in run
                .analysis_steps
                .iter()
                .filter(|s| s.status == "Completed")
            {
                context.previous_files.extend(&step.file_ids);
                if let Some(output) = &step.result_file {
                    context.previous_files.push(output.id);
                }
                if step.file_ids.is_empty() {
                    context.previous_names.extend(step.files.iter().cloned());
                }
            }
        }
        for turn in &thread[thread.len().saturating_sub(12)..] {
            context.history.push_str(&format!(
                "\nPrevious {}: {}",
                turn.author,
                compact(&turn.text, 650)
            ));
        }
    }
    context.history.push_str(decisions);
    context
}

// A follow-up starts with the last source versions and anything newly attached. Older
// materials remain available when explicitly named or requested through the catalogue.
fn working_files(
    all: &[FileInfo],
    request: &str,
    selected: &[Uuid],
    context: &Context,
) -> Vec<FileInfo> {
    let request = request.to_lowercase();
    // Put the files selected in the composer first, preserving the user's order.
    // An exact selection disambiguates two versions with the same display name.
    let mut working: Vec<_> = selected
        .iter()
        .filter_map(|id| all.iter().find(|f| f.id == *id))
        .cloned()
        .collect();
    let selected_count = working.len();
    let named = all.iter().filter(|f| {
        let name = f.name.to_lowercase();
        request.match_indices(&name).any(|(at, _)| {
            let is_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
            !request[..at].ends_with(is_name) && !request[at + name.len()..].starts_with(is_name)
        })
    });
    for f in named {
        if !working[..selected_count]
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(&f.name))
        {
            working.push(f.clone());
        }
    }
    if !working.is_empty() {
        return working;
    }
    let Some(previous) = context.previous_run else {
        return all.to_owned();
    };
    all.iter()
        .filter(|f| {
            f.created_at >= previous
                || context.previous_files.contains(&f.id)
                || context.previous_names.contains(&f.name)
        })
        .cloned()
        .collect()
}

fn manifest(files: &[FileInfo]) -> String {
    serde_json::to_string(
        &files
            .iter()
            .enumerate()
            .map(|(n, f)| json!({"index":n,"name":f.name, "kind":f.kind}))
            .collect::<Vec<_>>(),
    )
    .expect("serializable file list")
}

struct Runtime<'a> {
    app: &'a App,
    workspace: &'a str,
    account: Uuid,
    input: &'a Input,
    attempt: &'a Attempt,
    context: &'a Context,
}

// An ordinary stop releases unused funds. Ambiguous dispatch retains the individual step's hold.
struct End {
    status: &'static str,
    text: String,
}
impl End {
    fn stopped(text: impl Into<String>) -> Self {
        Self {
            status: "Blocked",
            text: text.into(),
        }
    }
    fn failed(text: impl Into<String>) -> Self {
        Self {
            status: "Failed",
            text: text.into(),
        }
    }
    fn uncertain(text: impl Into<String>) -> Self {
        Self {
            status: "Uncertain",
            text: text.into(),
        }
    }
    fn completed(text: String) -> Self {
        Self {
            status: "Completed",
            text,
        }
    }
}
impl From<Error> for End {
    fn from(error: Error) -> Self {
        Self::stopped(error.1)
    }
}

impl Runtime<'_> {
    async fn create_mission_report(&self, arguments: &Value) -> std::result::Result<String, End> {
        let content = match crate::mission_reports::parse(arguments) {
            Ok(content) => content,
            Err(error) => return Ok(error.1),
        };
        let mut tx = self.app.pool.begin().await.map_err(Error::from)?;
        let (mut ws, _) = db::load(&mut tx, self.workspace, true).await?;
        let actor = db::actor(&mut tx, &ws, self.account).await?;
        let i = self.index(&ws)?;
        if !crate::mission_reports::file(&mut ws, i, &actor, content)? {
            return Ok("A mission report has already been filed for this run.".into());
        }
        // The report and its local tool receipt become visible together.
        db::save(&mut tx, &ws).await?;
        tx.commit().await.map_err(Error::from)?;
        Ok("Mission report filed for the workspace owners. Its supporting run is linked.".into())
    }

    fn index(&self, ws: &Workspace) -> Result<usize> {
        ws.runs
            .iter()
            .position(|r| r.id == self.attempt.run_id && r.status == "Running")
            .ok_or_else(|| Error::conflict("This run is already settled or awaiting review."))
    }
    async fn begin_step(
        &self,
        tool: &str,
        model_estimate: i64,
        sandbox_price: Option<SandboxPrice>,
        files: Vec<String>,
    ) -> Result<()> {
        let mut tx = self.app.pool.begin().await?;
        let (mut ws, _) = db::load(&mut tx, self.workspace, true).await?;
        let actor = db::actor(&mut tx, &ws, self.account).await?;
        let agent = ws.agent(&self.input.agent_id).ok_or_else(Error::missing)?;
        let i = self.index(&ws)?;
        let current = agent.current();
        if !agent.can_chat(&actor)
            || actor.invited
            || agent.state != "Active"
            || agent.current_version != ws.runs[i].version
        {
            return Err(Error::conflict(
                "Agent access or its published version changed during this run.",
            ));
        }
        if !ws.current_period(&now()) {
            return Err(Error::conflict("The workspace funding period has ended."));
        }
        let run = &ws.runs[i];
        let accrued = cost(&run.analysis_steps, sandbox_price.as_ref())
            .ok_or_else(|| Error::unavailable("The step price needs review."))?;
        let projected = Charge::new(
            accrued.llm + model_estimate,
            accrued.tools + self.attempt.prep_tools,
        );
        let additional = projected.total() - run.charge.total() - run.hold;
        if projected.total() > current.per_run
            || ws.exposure(&agent.id) + additional > current.monthly
            || additional > ws.available()
        {
            return Err(Error::conflict(
                "Stopped before the next step because its estimate exceeds the available Credits or an agent limit.",
            ));
        }
        let run = &mut ws.runs[i];
        run.hold = projected.total() - run.charge.total();
        if projected.total() >= run.quote.total() {
            run.quote = projected;
        }
        let (app_price, sandbox_price) = if tool.starts_with("App tool · ") {
            (sandbox_price, None)
        } else {
            (None, sandbox_price)
        };
        run.analysis_steps.push(AnalysisStep {
            tool: tool.into(),
            status: "Running".into(),
            started_at: now(),
            elapsed_ms: 0,
            files,
            file_ids: vec![],
            result_file: None,
            usage: None,
            log_id: None,
            supplier_microusd: None,
            app_price,
            sandbox_price,
            model_credits: None,
        });
        db::journal(&mut tx, self.workspace, run).await?;
        db::save(&mut tx, &ws).await?;
        tx.commit().await?;
        Ok(())
    }
    async fn receipt(
        &self,
        status: &str,
        started: Instant,
        usage: Option<ModelUsage>,
        log_id: Option<String>,
        sandbox_executed: bool,
        files_read: &[&FileInfo],
    ) -> Result<()> {
        self.settle_step(
            status,
            started,
            usage,
            log_id,
            sandbox_executed,
            files_read,
            None,
        )
        .await
    }
    async fn settle_step(
        &self,
        status: &str,
        started: Instant,
        usage: Option<ModelUsage>,
        log_id: Option<String>,
        executed: bool,
        files_read: &[&FileInfo],
        observed: Option<SandboxPrice>,
    ) -> Result<()> {
        let mut tx = self.app.pool.begin().await?;
        let (mut ws, _) = db::load(&mut tx, self.workspace, true).await?;
        let i = self.index(&ws)?;
        let run = &mut ws.runs[i];
        let step = run
            .analysis_steps
            .last_mut()
            .filter(|s| s.status == "Running")
            .ok_or_else(Error::missing)?;
        step.status = status.into();
        step.elapsed_ms = started.elapsed().as_millis() as u64;
        step.log_id = log_id;
        for f in files_read {
            step.files.push(f.name.clone());
            step.file_ids.push(f.id);
        }
        step.usage = usage;
        if let Some(price) = step.sandbox_price.as_mut().or(step.app_price.as_mut()) {
            if let Some(actual) = observed {
                if price.icypeas.is_none() || actual.unit_cost() > price.unit_cost() {
                    return Err(Error::unavailable(
                        "The Icypeas receipt exceeds the reserved estimate.",
                    ));
                }
                *price = actual;
            }
            price.executed = executed;
        }
        let amount = cost(&run.analysis_steps, None)
            .ok_or_else(|| Error::unavailable("The usage receipt needs review."))?;
        // Manual runs can already have a fixed connection preparation charge at admission.
        let amount = Charge::new(amount.llm, amount.tools + self.attempt.prep_tools);
        if amount.total() > run.charge.total() + run.hold {
            return Err(Error::unavailable(
                "The receipt exceeded the approved amount.",
            ));
        }
        run.charge = amount;
        // Keep the single execution minimum funded across an otherwise free run.
        run.hold = i64::from(run.charge.total() == 0);
        run.model_usage = totals(&run.analysis_steps);
        db::journal(&mut tx, self.workspace, run).await?;
        db::save(&mut tx, &ws).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn model(
        &self,
        messages: &[ModelMessage],
        defs: &[ToolDefinition],
    ) -> std::result::Result<provider::Completion, End> {
        let transport = {
            let mut tx = self.app.pool.begin().await.map_err(Error::from)?;
            provider::resolve(
                self.app,
                &mut tx,
                self.workspace,
                self.attempt.config.provider,
            )
            .await?
        };
        let quote = provider::step_quote(&transport, messages, defs)
            .ok_or_else(|| End::stopped("The model estimate is unavailable."))?;
        self.begin_step("Model", quote, None, vec![]).await?;
        let started = Instant::now();
        let reply = provider::complete_step(
            self.app,
            &transport,
            messages,
            "",
            defs,
            provider::ReplyStyle::Chat,
        )
        .await;
        match reply {
            Ok(reply) => {
                self.receipt(
                    if reply.output_limited {
                        "Failed"
                    } else {
                        "Completed"
                    },
                    started,
                    reply.usage.clone(),
                    None,
                    false,
                    &[],
                )
                .await
                .map_err(|_| End::uncertain("The model receipt needs reconciliation."))?;
                if reply.output_limited {
                    return Err(End::failed(provider::OUTPUT_LIMIT_NOTICE));
                }
                Ok(reply)
            }
            Err(provider::DispatchError::Uncertain) => Err(End::uncertain(
                "The model outcome could not be confirmed. Its reservation is held for review.",
            )),
            Err(e) => {
                if matches!(e, provider::DispatchError::OpenAiUnauthorized)
                    && let provider::Transport::OpenAi(original) = &transport
                {
                    let mut tx = self.app.pool.begin().await.map_err(Error::from)?;
                    if let Ok(provider::Transport::OpenAi(current)) =
                        provider::resolve(self.app, &mut tx, self.workspace, Provider::Openai).await
                        && current == *original
                    {
                        sqlx::query(
                            "UPDATE provider_links SET status='invalid' WHERE workspace=$1",
                        )
                        .bind(self.workspace)
                        .execute(&mut *tx)
                        .await
                        .map_err(Error::from)?;
                        tx.commit().await.map_err(Error::from)?;
                    }
                }
                self.receipt("Blocked", started, None, None, false, &[])
                    .await?;
                Err(End::stopped(
                    "The selected model is unavailable. Check the provider connection.",
                ))
            }
        }
    }

    async fn tool(
        &self,
        client: &Analysis,
        sid: &str,
        call: &ToolFunction,
        files: &mut Vec<FileInfo>,
    ) -> std::result::Result<String, End> {
        let args = &call.arguments;
        let mut input_paths = Vec::new();
        let mut names = Vec::new();
        let mut output = None;
        let mut source_index = None;
        let code = match call.name.as_str() {
            "inspect_file" => match inspection(args, files) {
                Ok(code) => Some(code),
                Err(message) => return Ok(message.into()),
            },
            "run_python_file" if args.get("source").is_some() => {
                let source = args["source"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 8000);
                if source.is_none()
                    || args.get("index").is_some()
                    || !args["output"]
                        .as_str()
                        .is_some_and(|s| s.to_ascii_lowercase().ends_with(".py"))
                {
                    return Ok("Supply source and a .py output filename, or select an existing script by index.".into());
                }
                source.map(str::to_owned)
            }
            "run_python_file" => {
                source_index = args["index"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|i| {
                        files
                            .get(*i)
                            .is_some_and(|f| f.path.ends_with(".py") || f.path.ends_with(".txt"))
                    });
                if source_index.is_none() {
                    return Ok("Choose a Python or text script from the manifest.".into());
                }
                None
            }
            "analyze_python" => match args["code"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 8000)
            {
                Some(code) => Some(code.to_string()),
                None => return Ok("Invalid Python input.".into()),
            },
            "discover_tools"
                if args["query"]
                    .as_str()
                    .is_some_and(|q| !q.trim().is_empty() && q.len() <= 300) =>
            {
                None
            }
            "discover_tools" => return Ok("Supply a short discovery query.".into()),
            _ => return Ok("That tool is unavailable in this session.".into()),
        };
        let python = code.is_some() || source_index.is_some();
        if python {
            // Preserve exactly the model's manifest indices across every step.
            // The workbench snapshots and validates only files actually opened by its readers.
            if files.iter().any(|f| f.expires_at <= Utc::now()) {
                return Err(End::stopped(
                    "A temporary file expired during analysis. Refresh the files before retrying.",
                ));
            }
            input_paths.extend(files.iter().map(|f| (f.path.clone(), f.sha256.clone())));
            if call.name != "inspect_file"
                && let Some(name) = args["output"].as_str().filter(|s| !s.is_empty())
            {
                if source_index.is_some() && !name.to_ascii_lowercase().ends_with(".py") {
                    return Ok("Choose a .py filename to download the executed source.".into());
                }
                let Ok((id, path)) = analysis_files::output_path(name) else {
                    return Ok("Choose a supported output filename.".into());
                };
                names.push(name.into());
                output = Some((id, path, name.to_owned()));
            }
        }
        self.begin_step(
            match call.name.as_str() {
                "inspect_file" => "Inspect file",
                "analyze_python" | "run_python_file" => "Remote Python",
                _ => "Tool discovery",
            },
            0,
            python.then(|| SandboxPrice::quote(self.app.config.analysis_python_microusd)),
            names,
        )
        .await?;
        let started = Instant::now();
        let query = args["query"].as_str().unwrap_or("");
        if !python && let Some(cached) = self.app.discovery_cache.get(sid, query) {
            self.receipt("Reused", started, None, None, false, &[])
                .await?;
            return Ok(cached);
        }
        let receipt = if python {
            client
                .execute_python(
                    sid,
                    code.as_deref(),
                    source_index,
                    &input_paths,
                    output.as_ref().map(|(_, p, _)| p.as_str()),
                )
                .await
        } else {
            client.discover(sid, args["query"].as_str().unwrap()).await
        };
        let MetaResult {
            read_files,
            text,
            log_id,
            success,
            capacity_limited,
            sandbox_executed,
        } = receipt.map_err(|_| {
            End::uncertain(
                "Composio's execution receipt is unavailable. Check Activity before retrying.",
            )
        })?;
        self.receipt(
            if success {
                "Completed"
            } else if capacity_limited {
                "Blocked"
            } else {
                "Failed"
            },
            started,
            None,
            log_id,
            sandbox_executed,
            &files
                .iter()
                .filter(|f| read_files.contains(&f.path))
                .collect::<Vec<_>>(),
        )
        .await
        .map_err(|_| End::uncertain("The tool receipt needs reconciliation."))?;
        if capacity_limited {
            return Err(End::stopped(
                "The remote analysis service is at its active sandbox limit. This tool did not run. Try again after a sandbox becomes available. Completed steps are listed in the receipt.",
            ));
        }
        if success && !python {
            self.app.discovery_cache.insert(sid, query, &text);
        }
        let mut observation = if success {
            compact(&text, RESULT_LIMIT)
        } else {
            format!("Tool failed: {}", compact(&text, 600))
        };
        if success && let Some((id, path, name)) = output {
            match analysis_files::register_result(
                self.app,
                self.workspace,
                &self.attempt.actor.id,
                &self.input.agent_id,
                &self.attempt.run_id,
                sid,
                id,
                &name,
                &path,
            )
            .await
            {
                Ok(f) => {
                    observation.push_str(&format!(
                        "\nVerified downloadable file: {} (now files[{}]).",
                        f.name,
                        files.len()
                    ));
                    files.push(f);
                }
                Err(_) => observation.push_str(
                    "\nNo downloadable file was verified. Do not claim a file was delivered.",
                ),
            }
        }
        Ok(observation)
    }

    async fn drive(
        &self,
        review: &mut Option<crate::review_requests::Proposal>,
    ) -> std::result::Result<String, End> {
        let remote = !self.app.config.composio_key.trim().is_empty()
            && self.input.kind != "Scheduled"
            && !self.input.shared;
        let all = if remote {
            analysis_files::available(
                self.app,
                self.workspace,
                &self.attempt.actor.id,
                &self.input.agent_id,
            )
            .await?
        } else {
            Vec::new()
        };
        if self
            .input
            .attachment_ids
            .iter()
            .any(|id| !all.iter().any(|f| f.id == *id))
        {
            return Err(End::stopped(
                "An attached file expired before analysis. Restore it or attach it again.",
            ));
        }
        let mut files = working_files(
            &all,
            &self.input.text,
            &self.input.attachment_ids,
            self.context,
        );
        let mut defs = if remote { definitions() } else { vec![] };
        if !self.input.shared {
            defs.extend(app_access::definitions());
            defs.push(crate::review_requests::tool());
        }
        defs.push(crate::mission_reports::tool());
        if files.len() < all.len() {
            defs.push(ToolDefinition {
                name: "list_chat_files".into(),
                description: "Expose earlier files in this private chat if the user asks for older or additional material outside the current working files. A follow-up about the same material uses the current working files.".into(),
                parameters: json!({"type":"object","properties":{},"additionalProperties":false}),
            });
        }
        let prompt = format!(
            "Agent job: {}\nWorkspace instructions: {}\nInspect documents or preview tables with inspect_file(index). Use analyze_python to calculate across all relevant records or create a download. The Python expression files[N] selects index N in this request's manifest. Always look up the filename in the current manifest, including on follow-ups. Produce requested files with the matching writer and output filename. Cite only observed values.{}\nCurrent working files: {}\nCurrent user task: {}",
            self.attempt.config.job,
            self.attempt.config.instructions,
            self.context.history,
            manifest(&files),
            self.input.text
        );
        let selected: std::collections::BTreeSet<_> = self
            .attempt
            .config
            .catalog_selections
            .iter()
            .filter(|s| s.kind == "tools")
            .map(|s| &s.toolkit)
            .collect();
        let mut initial = if remote {
            prompt
        } else {
            self.attempt.prompt.clone()
        };
        initial.push_str(&format!("\nYour name: {}.", self.attempt.config.name));
        if !selected.is_empty() {
            initial.push_str(&format!(
                "\nApp names for routing (verify access): {}.",
                json!(selected)
            ));
        }
        let mut messages = vec![ModelMessage::user(initial)];
        let client = if remote {
            Some(Analysis::new(&self.app.config.composio_key).map_err(End::stopped)?)
        } else {
            None
        };
        let mut session = None;
        let mut used = 0;
        loop {
            let reply = self
                .model(&messages, if used < MAX_TOOLS { &defs } else { &[] })
                .await?;
            let Some(continuation) = reply.continuation else {
                return Ok(reply.text);
            };
            if used >= MAX_TOOLS {
                return Err(End::failed(
                    "The agent reached its tool limit before producing a final answer.",
                ));
            }
            messages.push(continuation);
            let single_lookup = used == 0
                && reply.calls.len() == 1
                && self.input.kind == "Chat"
                && self.input.attachment_ids.is_empty();
            for call in reply.calls {
                let observation = if used < MAX_TOOLS {
                    used += 1;
                    if !defs
                        .iter()
                        .any(|allowed| allowed.name == call.function.name)
                    {
                        "That tool is unavailable on this step.".into()
                    } else if call.function.name == crate::mission_reports::TOOL {
                        self.create_mission_report(&call.function.arguments).await?
                    } else if call.function.name == "check_app_access" {
                        match self
                            .check_app_tool(&call.function.arguments, single_lookup)
                            .await?
                        {
                            app_access::AccessCheck::Reply(text) => return Ok(text),
                            app_access::AccessCheck::Observation(text) => text,
                        }
                    } else if call.function.name == "use_app_tool" {
                        self.use_app(&call.function.arguments).await?
                    } else if call.function.name == "request_review" {
                        match crate::review_requests::parse(
                            &call.function.arguments,
                            self.context.previous_reply.as_deref(),
                        ) {
                            Ok(proposal) => {
                                self.begin_step("Request review", 0, None, vec![]).await?;
                                let body = proposal.body.clone().unwrap_or_default();
                                *review = Some(proposal);
                                return Ok(body);
                            }
                            Err(error) => error.1,
                        }
                    } else if call.function.name == "list_chat_files" && remote {
                        let started = Instant::now();
                        self.begin_step("List chat files", 0, None, vec![]).await?;
                        for file in &all {
                            if !files.iter().any(|f| f.id == file.id) {
                                files.push(file.clone());
                            }
                        }
                        self.receipt("Completed", started, None, None, false, &[])
                            .await?;
                        manifest(&files)
                    } else if let Some(client) = &client {
                        let sid = match &session {
                            Some(s) => s,
                            None => session.insert(
                                analysis_files::session(
                                    self.app,
                                    self.workspace,
                                    &self.attempt.actor.id,
                                    &self.input.agent_id,
                                )
                                .await?,
                            ),
                        };
                        self.tool(client, sid, &call.function, &mut files).await?
                    } else {
                        "That tool is unavailable.".into()
                    }
                } else {
                    "Skipped because this turn's tool budget is exhausted.".into()
                };
                messages.push(ModelMessage::tool_result_with_call_id(
                    call.id,
                    call.call_id,
                    observation,
                ));
            }
            if used == MAX_TOOLS {
                messages.push(ModelMessage::user("The step limit has been reached. Summarize only verified findings and disclose any remaining work."));
            }
        }
    }
}

pub(super) async fn run(
    app: &App,
    workspace: &str,
    account: Uuid,
    input: Input,
    attempt: Attempt,
    context: Context,
) -> Result<Json<Value>> {
    let rt = Runtime {
        app,
        workspace,
        account,
        input: &input,
        attempt: &attempt,
        context: &context,
    };
    let mut proposal = None;
    let mut end = match rt.drive(&mut proposal).await {
        Ok(text) => End::completed(text),
        Err(end) => end,
    };
    let mut tx = app.pool.begin().await?;
    let (mut ws, _) = db::load(&mut tx, workspace, true).await?;
    let i = rt.index(&ws)?;
    let user = db::actor(&mut tx, &ws, account).await;
    let visible = user
        .as_ref()
        .is_ok_and(|p| ws.agent(&input.agent_id).is_some_and(|a| a.can_chat(p)));
    if end.status != "Uncertain" {
        let run = &mut ws.runs[i];
        if run.charge.total() == 0 && run.analysis_steps.iter().any(|s| s.status == "Completed") {
            run.charge = Charge::new(0, 0);
        }
        run.hold = 0;
    }
    if let Some(proposal) = proposal {
        let queued = if let Ok(actor) = &user
            && visible
        {
            crate::review_requests::queue(&mut ws, i, actor, proposal)
        } else {
            Err(Error::forbidden())
        };
        if let Err(error) = queued {
            end = End::stopped(error.1);
        }
    }
    let run = &mut ws.runs[i];
    if let Some(step) = run
        .analysis_steps
        .last_mut()
        .filter(|s| s.status == "Running")
    {
        step.status = end.status.into();
    }
    if run.approval_id.is_none() {
        run.status = end.status.into();
    }
    run.note = if visible {
        compact(&end.text, 5000)
    } else {
        "Access changed during this run.".into()
    };
    let message = Message {
        id: id(),
        author: "agent".into(),
        text: if visible && run.approval_id.is_some() {
            end.text.clone()
        } else {
            run.note.clone()
        },
        person_id: None,
        citations: vec![],
        run_id: Some(run.id.clone()),
        request_id: Some(input.request_id.clone()),
        attachments: if visible {
            run.generated_files()
        } else {
            vec![]
        },
    };
    db::journal(&mut tx, workspace, run).await?;
    if input.kind == "Chat" {
        ws.chats
            .entry(chat_key(&input.agent_id, &attempt.actor.id))
            .or_default()
            .push(message);
    }
    let revision = db::save(&mut tx, &ws).await?;
    let result = match user {
        Ok(actor) => {
            response(
                app,
                &mut tx,
                &mut ws,
                actor,
                revision,
                &attempt.run_id,
                false,
            )
            .await
        }
        Err(e) => Err(e),
    };
    tx.commit().await?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter::{PricingReceipt, Rates};

    #[test]
    fn published_agents_cannot_retrieve_retired_sources_or_replay_their_outputs() {
        let mut seeds: Vec<Workspace> = serde_json::from_str(include_str!("../seed.json")).unwrap();
        let ws = &mut seeds[0];
        let agent = ws.agent("north-atlas").unwrap().clone();
        let actor = ws
            .people
            .iter()
            .find(|p| p.id == "camille")
            .unwrap()
            .clone();
        assert!(!agent.current().source_ids.is_empty());
        ws.sources[0].passage = "Retired library sentinel".into();
        let thread = ws.chats.get_mut(&chat_key(&agent.id, &actor.id)).unwrap();
        thread[0].text = "Ordinary chat sentinel".into();
        thread[1].text = "Retired reply sentinel".into();
        let input: Input = serde_json::from_value(
            json!({"agentId":agent.id,"requestId":"simulated","kind":"Chat","text":"Follow up"}),
        )
        .unwrap();
        for explicit_citations in [true, false] {
            if !explicit_citations {
                ws.chats.get_mut(&chat_key(&agent.id, &actor.id)).unwrap()[1]
                    .citations
                    .clear();
                ws.runs
                    .iter_mut()
                    .find(|r| r.id == "north-run-1")
                    .unwrap()
                    .cited_source_ids
                    .push("north-playbook".into());
            }
            let (prompt, decisions) =
                crate::run::make_prompt(ws, &actor, &agent, agent.current(), &input);
            let sandbox = context(ws, &actor, &input, &decisions);
            for history in [prompt, sandbox.history] {
                assert!(history.contains("Ordinary chat sentinel"));
                assert!(!history.contains("Retired"));
            }
            assert!(sandbox.previous_reply.is_none());
        }
    }

    #[test]
    fn followups_keep_source_versions_and_new_attachments_and_can_reopen_named_older_files() {
        let now = Utc::now();
        let make_file = |name: &str, seconds| FileInfo {
            id: Uuid::new_v4(),
            name: name.into(),
            path: "opaque".into(),
            size: 1,
            kind: "input".into(),
            created_at: now + chrono::Duration::seconds(seconds),
            expires_at: now + chrono::Duration::days(1),
            saved: false,
            sha256: None,
        };
        let all = vec![
            make_file("data.txt", -90),
            make_file("old-data.txt", -70),
            make_file("transcript.vtt.txt", 10),
        ];
        let context = Context {
            history: String::new(),
            previous_run: Some(now),
            previous_reply: None,
            previous_files: vec![all[1].id],
            previous_names: vec![],
        };
        let ids = |prompt| {
            working_files(&all, prompt, &[], &context)
                .into_iter()
                .map(|f| f.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("Repeat that analysis"), [all[1].id, all[2].id]);
        assert_eq!(ids("Use OLD-DATA.TXT."), [all[1].id]);
        assert_eq!(
            ids("Compare data.txt with transcript.vtt.txt."),
            [all[0].id, all[2].id]
        );
        let mut versions = all.clone();
        versions.push(make_file("data.txt", 5));
        let selected = [versions[3].id];
        let actual: Vec<_> = working_files(
            &versions,
            "Compare data.txt and old-data.txt",
            &selected,
            &context,
        )
        .into_iter()
        .map(|f| f.id)
        .collect();
        assert_eq!(actual, [versions[3].id, versions[1].id]);
    }

    fn step(llm_microusd_per_million: u64, tool_microusd: u64) -> AnalysisStep {
        let rate = Rates {
            cached_microusd_per_million: 0,
            uncached_microusd_per_million: llm_microusd_per_million,
            output_microusd_per_million: 1,
        };
        let time = Utc::now();
        AnalysisStep {
            tool: "synthetic receipt".into(),
            status: "Completed".into(),
            started_at: time.to_rfc3339(),
            elapsed_ms: 10,
            files: vec![],
            file_ids: vec![],
            result_file: None,
            log_id: None,
            supplier_microusd: Some(tool_microusd),
            sandbox_price: None,
            app_price: None,
            model_credits: None,
            usage: Some(ModelUsage {
                reasoning_effort: None,
                reasoning_tokens: None,
                input_tokens: 1_000_000,
                output_tokens: 0,
                cached_input_tokens: Some(0),
                uncached_input_tokens: Some(1_000_000),
                lower_applicable_rate: false,
                pricing: Some(PricingReceipt {
                    version: "test".into(),
                    dispatched: time,
                    received: time,
                    provider_response_id: None,
                    applicable_rates: vec![rate],
                    min_model_units: 1,
                    max_model_units: 1,
                }),
            }),
        }
    }

    #[test]
    fn multi_step_meter_rounds_once_and_does_not_charge_a_second_execution_floor() {
        let steps = [step(300, 100), step(300, 100), step(300, 100)];
        assert!(matches!(
            cost(&steps, None),
            Some(Charge {
                llm: 1,
                tools: 0,
                execution: 0
            })
        ));
        assert_eq!(totals(&steps).unwrap().input_tokens, 3_000_000);
        let steps = [step(900, 700), step(200, 100)];
        assert!(matches!(
            cost(&steps, None),
            Some(Charge {
                llm: 1,
                tools: 1,
                execution: 0
            })
        ));
    }

    #[test]
    fn sandbox_list_price_applies_from_first_execution_and_rounds_with_the_run() {
        let quote = SandboxPrice::quote(0);
        assert_eq!(quote.list_microusd, Some(100));
        assert_eq!(quote.retail_microusd, 200);
        assert_eq!(SandboxPrice::quote(30_000).retail_microusd, 60_000);
        let mut call = step(0, 0);
        call.usage = None; // BYOK or a tool-only run
        call.sandbox_price = Some(quote.clone());
        assert_eq!(cost(&[call.clone()], None).unwrap().tools, 0);
        assert_eq!(cost(&[], Some(&quote)).unwrap().tools, 1);
        call.sandbox_price.as_mut().unwrap().executed = true;
        assert_eq!(cost(&[call.clone()], None).unwrap().tools, 1);
        assert_eq!(cost(&vec![call.clone(); 15], None).unwrap().tools, 1);
        assert_eq!(
            cost(&vec![call.clone(); 15], Some(&quote)).unwrap().tools,
            2
        );
        let model = step(1450, 0);
        let projected = cost(std::slice::from_ref(&model), Some(&quote)).unwrap();
        let settled = cost(&[model, call], None).unwrap();
        assert!(projected == settled);
        assert_eq!((settled.llm, settled.tools, settled.total()), (1, 1, 2));
    }

    #[test]
    fn byok_has_no_managed_model_charge_and_cached_discovery_has_no_supplier_fee() {
        let mut byok = step(0, 0);
        byok.usage.as_mut().unwrap().pricing = None;
        let mut discovery = byok.clone();
        discovery.usage = None;
        discovery.status = "Reused".into();
        let charge = cost(&[byok, discovery], None).unwrap();
        assert_eq!(charge.total(), 0);
        assert_eq!(Charge::new(charge.llm, charge.tools).total(), 1);
    }
}
