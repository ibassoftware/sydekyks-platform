use crate::{
    error::{Error, Result},
    model::{Person, Role, Run, Workspace, now},
    work,
};
use rig::completion::ToolDefinition;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const TOOL: &str = "create_mission_report";

pub fn tool() -> ToolDefinition {
    ToolDefinition {
        name: TOOL.into(),
        description: "File an optional, concise update for workspace owners. Use when the user's request or published mission instructions call for reporting a significant outcome, exception, recovery, or decision. Routine success stays in Activity. Include only facts established in this mission; identify unverified information. Share only the business update, never credentials, private transcripts or file contents. A report informs a manager; a request for approval uses request_review. The platform attaches the current run automatically.".into(),
        parameters: json!({"type":"object","properties":{
            "title":{"type":"string","maxLength":160,"description":"A plain-language headline about the outcome."},
            "outcome":{"type":"string","maxLength":1500,"description":"State the observed facts in one or two short sentences. Save consequences for the impact field."},
            "impact":{"type":"string","maxLength":1000,"description":"State the business consequence once. Distinguish a possible risk from a confirmed loss."},
            "nextAction":{"type":"string","maxLength":700,"description":"Optional. A concrete next step or decision when someone needs to act."}
        },"required":["title","outcome","impact"],"additionalProperties":false}),
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Content {
    pub title: String,
    pub outcome: String,
    pub impact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
}

pub fn parse(args: &Value) -> Result<Content> {
    let mut c: Content = serde_json::from_value(args.clone())
        .map_err(|_| Error::bad("Supply a report title, what happened, and why it matters."))?;
    let field = |s: &str, max| -> Result<String> {
        let s = s.trim();
        if s.is_empty()
            || s.chars().count() > max
            || s.chars().any(|c| char::is_control(c) && c != '\n')
        {
            return Err(Error::bad(
                "Keep the report fields concise and use plain text.",
            ));
        }
        Ok(s.to_owned())
    };
    c.title = field(&c.title, 160)?;
    c.outcome = field(&c.outcome, 1500)?;
    c.impact = field(&c.impact, 1000)?;
    c.next_action = c
        .next_action
        .filter(|s| !s.trim().is_empty())
        .map(|s| field(&s, 700))
        .transpose()?;
    Ok(c)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionReport {
    pub agent_name: String,
    pub created_at: String,
    #[serde(flatten)]
    pub content: Content,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub run_id: String,
    #[serde(flatten)]
    pub report: MissionReport,
}

pub fn file(ws: &mut Workspace, index: usize, person: &Person, content: Content) -> Result<bool> {
    let run = &ws.runs[index];
    let agent = ws.agent(&run.agent_id).ok_or_else(Error::missing)?;
    work::allow(
        !person.invited
            && agent.can_chat(person)
            && person.id == run.by
            && agent.state == "Active"
            && run.version > 0
            && agent.current_version == run.version
            && run.status == "Running",
    )?;
    if run.mission_report.is_some() {
        return Ok(false);
    }
    let report = MissionReport {
        agent_name: agent.current().name.clone(),
        created_at: now(),
        content,
    };
    let run = &mut ws.runs[index];
    run.analysis_steps.push(crate::model::AnalysisStep {
        tool: "Create mission report".into(),
        status: "Completed".into(),
        started_at: report.created_at.clone(),
        ..Default::default()
    });
    run.mission_report = Some(report);
    Ok(true)
}

pub fn visible(ws: &Workspace, person: &Person, run: &Run) -> bool {
    !person.invited
        && person.role != Role::Partner
        && (person.role == Role::Owner || (person.id == run.by && ws.can_run_read(person, run)))
        && run.cited_source_ids.iter().all(|id| {
            ws.sources
                .iter()
                .any(|s| &s.id == id && s.status == "Ready" && ws.can_source(person, s))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn report() -> Content {
        parse(&json!({"title":"Shipment delayed","outcome":"The shipment missed its scheduled pickup.","impact":"Delivery is now at risk.","nextAction":"Choose a new pickup window."})).unwrap()
    }

    #[test]
    fn report_is_optional_idempotent_and_does_not_share_the_private_receipt() {
        let tenants: Vec<Workspace> = serde_json::from_str(include_str!("../seed.json")).unwrap();
        let mut ws = tenants[0].clone();
        let person = |id: &str| ws.people.iter().find(|p| p.id == id).unwrap().clone();
        let (author, owner, other, partner) = (
            person("leo"),
            person("camille"),
            person("dina"),
            person("ren"),
        );
        let i = ws
            .runs
            .iter()
            .position(|r| r.kind == "Chat" && r.by == author.id)
            .unwrap();
        let id = ws.runs[i].id.clone();
        ws.runs[i].status = "Running".into();
        ws.runs[i].shared = false;
        ws.runs[i].cited_source_ids.clear();
        let initial_charge = ws.runs[i].charge.total();
        assert!(db::view(&ws, owner.clone(), 1).mission_reports.is_empty());
        assert!(file(&mut ws, i, &other, report()).is_err());
        assert!(file(&mut ws, i, &author, report()).unwrap());
        assert!(!file(&mut ws, i, &author, report()).unwrap());
        assert_eq!(
            ws.runs[i]
                .analysis_steps
                .iter()
                .filter(|s| s.tool == "Create mission report")
                .count(),
            1
        );
        assert_eq!(ws.runs[i].charge.total(), initial_charge);
        let owner_view = db::view(&ws, owner.clone(), 1);
        assert_eq!(owner_view.mission_reports.len(), 1);
        assert_eq!(owner_view.mission_reports[0].run_id, id);
        assert!(!owner_view.tenant.runs.iter().any(|r| r.id == id));
        assert_eq!(db::view(&ws, author.clone(), 1).mission_reports.len(), 1);
        assert!(db::view(&ws, other, 1).mission_reports.is_empty());
        assert!(db::view(&ws, partner.clone(), 1).mission_reports.is_empty());
        ws.runs[i].shared = true;
        let partner_view = db::view(&ws, partner, 1);
        assert!(partner_view.mission_reports.is_empty());
        assert!(
            partner_view
                .tenant
                .runs
                .iter()
                .all(|r| r.mission_report.is_none())
        );
        ws.runs[i].cited_source_ids.push("retired-source".into());
        assert!(db::view(&ws, owner, 1).mission_reports.is_empty());
        let other_tenant = &tenants[1];
        assert!(
            db::view(other_tenant, other_tenant.people[0].clone(), 1)
                .mission_reports
                .is_empty()
        );
    }

    #[test]
    fn rejects_empty_or_oversized_content_and_forged_receipt_or_audience() {
        let base = json!({"title":"Resolved","outcome":"Confirmed delivery.","impact":"Orders can resume."});
        assert!(parse(&base).unwrap().next_action.is_none());
        for (key, value) in [
            ("impact", " "),
            ("runId", "other-run"),
            ("recipient", "other-tenant"),
            ("title", &"x".repeat(161)),
        ] {
            let mut args = base.clone();
            args[key] = json!(value);
            assert!(parse(&args).is_err());
        }
    }
}
