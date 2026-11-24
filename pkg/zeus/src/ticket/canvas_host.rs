use gpui::{Context, Entity};

use crate::commands::CommandContext;
use crate::labels::tickets_ui as labels;
use crate::project::canvas::CanvasView;
use crate::settings::store::Workspace;
use hades::project::canvas::{
    CanvasBlock, CanvasBuiltins, CanvasCommit, CanvasGateState, CanvasLanding, CanvasSelection, CanvasSelectionKind,
    CanvasStage, CanvasStageStatus, CanvasSurface, CommitItem, StatusKind,
};
use hades::project::{CanvasTab, CanvasTabScripts};
use hades::ticket::{SequenceDefinition, TicketCanvasScripts, TicketDetail, TicketState};

use super::page::Tab;

/// Fills a ticket tab's body: Changes is Yach's own; Context is the agent-written script.
/// Returns whether the selected record's capture is unavailable.
pub(crate) fn show<T>(
    canvas: &Entity<CanvasView>,
    detail: &TicketDetail,
    selected: Option<CanvasSelection>,
    tab: Tab,
    (surface, width): (CanvasSurface, f64),
    context: CommandContext,
    cx: &mut Context<T>,
) -> bool {
    canvas.update(cx, |canvas, _| {
        canvas.set_read_only(detail.view.ticket.state != TicketState::Active);
    });
    let builtins = detail.canvas_builtins(surface, width, selected.clone());
    if tab == Tab::Flows {
        let mut blocks = changes_blocks(detail, &builtins);
        if matches!(context, CommandContext::Ticket { .. })
            && editable_stage_heading(detail, selected.as_ref(), surface).is_some()
            && matches!(blocks.first(), Some(CanvasBlock::SectionHeading { .. }))
        {
            blocks.remove(0);
        }
        canvas.update(cx, |canvas, cx| {
            canvas.set_native(blocks, builtins, Workspace::Ticket, context, cx)
        });
        return false;
    }
    let script = script(detail, selected.as_ref(), tab, surface);
    let unavailable = script.is_err();
    canvas.update(cx, |canvas, cx| {
        canvas.update(script.ok().flatten(), builtins, Workspace::Ticket, context, cx)
    });
    unavailable
}

/// The full live page owns the editable heading; other surfaces keep the canvas heading.
pub(crate) fn editable_stage_heading(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    surface: CanvasSurface,
) -> Option<(u32, String)> {
    let selected = selected?;
    if surface != CanvasSurface::Page
        || detail.view.ticket.state != TicketState::Active
        || selected.kind != CanvasSelectionKind::Flow
    {
        return None;
    }
    let entry = detail.view.ticket.entries.iter().find(|entry| {
        entry.stage_number as usize == selected.stage_number
            && matches!(entry.definition, SequenceDefinition::Stage { .. })
    })?;
    Some((entry.stage_number, entry.definition.step_name(entry.stage_number)))
}

/// The native Changes body: the selected stage's flow, gate, actor and landing, then the ticket's commits.
/// Stage details may be unavailable at a reduced record level; the live sequence outline still shows.
fn changes_blocks(detail: &TicketDetail, builtins: &CanvasBuiltins) -> Vec<CanvasBlock> {
    let ticket = &builtins.ticket;
    let selected = ticket
        .selected
        .as_ref()
        .map(|selected| selected.stage_number);
    let detailed = ticket.stages.as_deref().unwrap_or_default();
    let outline = detail.stage_outline();
    let mut blocks = if let Some(stage) = selected.and_then(|number| {
        detailed
            .iter()
            .find(|stage| stage.stage_number as usize == number)
    }) {
        stage_blocks(stage)
    } else if let Some((_, name, status)) =
        selected.and_then(|number| outline.iter().find(|(stage, ..)| *stage as usize == number))
    {
        let (status, text) = stage_status(status);
        vec![
            CanvasBlock::SectionHeading { text: name.clone() },
            CanvasBlock::StatusLine {
                status,
                reason: text.to_owned(),
            },
        ]
    } else if outline.is_empty() {
        vec![CanvasBlock::Text {
            text: labels::CHANGES_NO_STAGES.to_owned(),
        }]
    } else {
        outline
            .iter()
            .map(|(_, name, status)| {
                let (status, text) = stage_status(status);
                CanvasBlock::StatusLine {
                    status,
                    reason: labels::changes_stage_line(name, text),
                }
            })
            .collect()
    };
    let commits = ticket.commits.as_deref().unwrap_or_default();
    if !commits.is_empty() {
        blocks.push(CanvasBlock::SectionHeading {
            text: labels::CHANGES_COMMITS.to_owned(),
        });
        blocks.push(CanvasBlock::CommitList {
            commits: commits.iter().map(commit_item).collect(),
        });
    }
    blocks
}

fn stage_blocks(stage: &CanvasStage) -> Vec<CanvasBlock> {
    let (status, text) = stage_status(&stage.status);
    let mut blocks = vec![
        CanvasBlock::SectionHeading {
            text: stage_name(stage),
        },
        CanvasBlock::StatusLine {
            status,
            reason: text.to_owned(),
        },
    ];
    let mut facts = Vec::new();
    if let Some(actor) = stage
        .actor
        .as_ref()
        .filter(|actor| !actor.trim().is_empty())
    {
        facts.push((labels::CHANGES_ACTING, actor.clone()));
    }
    if let Some(state) = stage.gate.as_ref().and_then(|gate| gate.state.as_ref()) {
        facts.push((labels::CHANGES_GATE, gate_state(state).to_owned()));
    }
    if let Some(landing) = &stage.landing {
        facts.push((labels::CHANGES_LANDING, landing_state(landing).to_owned()));
    }
    blocks.extend(
        facts
            .into_iter()
            .map(|(label, value)| CanvasBlock::LabelValue {
                label: label.to_owned(),
                value,
            }),
    );
    if let Some(reason) = &stage.blocked_reason {
        blocks.push(CanvasBlock::Text {
            text: crate::labels::ticket::landing_note(reason),
        });
    }
    blocks
}

fn stage_name(stage: &CanvasStage) -> String {
    stage
        .flow_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| labels::changes_stage(stage.stage_number))
}

fn stage_status(status: &CanvasStageStatus) -> (StatusKind, &'static str) {
    match status {
        CanvasStageStatus::Upcoming => (StatusKind::Waiting, labels::CHANGES_UPCOMING),
        CanvasStageStatus::Running => (StatusKind::Running, labels::CHANGES_RUNNING),
        CanvasStageStatus::Finished => (StatusKind::Passed, labels::CHANGES_FINISHED),
        CanvasStageStatus::Waiting => (StatusKind::Waiting, labels::CHANGES_WAITING),
        CanvasStageStatus::Failed => (StatusKind::Failed, labels::CHANGES_FAILED),
    }
}

fn gate_state(state: &CanvasGateState) -> &'static str {
    match state {
        CanvasGateState::WaitingForWork => labels::GATE_WAITING_FOR_WORK,
        CanvasGateState::WaitingForApproval => labels::GATE_WAITING_FOR_APPROVAL,
        CanvasGateState::Blocked => labels::GATE_BLOCKED,
        CanvasGateState::Open => labels::GATE_OPEN,
        CanvasGateState::Overridden => labels::GATE_OVERRIDDEN,
        CanvasGateState::Declined => labels::GATE_DECLINED,
    }
}

fn landing_state(landing: &CanvasLanding) -> &'static str {
    match landing {
        CanvasLanding::Landed => labels::LANDING_LANDED,
        CanvasLanding::LandedWithoutWork => labels::LANDING_NO_WORK,
        CanvasLanding::NotLanded => labels::LANDING_NOT_LANDED,
        CanvasLanding::Unavailable => labels::LANDING_UNAVAILABLE,
    }
}

fn commit_item(commit: &CanvasCommit) -> CommitItem {
    CommitItem {
        id: commit.id.clone(),
        summary: commit.summary.clone(),
        has_record: commit.has_record,
    }
}

/// Resolve the selected record's script without substituting live scripts for missing captures.
fn script(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    tab: Tab,
    surface: CanvasSurface,
) -> Result<Option<(String, String)>, ()> {
    let (canvas_tab, id) = match tab {
        Tab::Context => (CanvasTab::Context, "context.page"),
        // Changes is native and Manage is the ticket's Sonya conversation; neither is a canvas.
        Tab::Flows | Tab::Manage => return Ok(None),
    };
    let source = match detail.canvas_scripts(selected) {
        TicketCanvasScripts::Current(scripts) => scripts
            .and_then(|scripts| scripts.tab(canvas_tab))
            .map(|tab| effective_source(tab, surface)),
        TicketCanvasScripts::Captured(scripts) => scripts
            .and_then(|scripts| scripts.tab(canvas_tab))
            .map(|tab| effective_source(tab, surface)),
        TicketCanvasScripts::RawCapture(scripts) => (*scripts)
            .as_ref()
            .and_then(|scripts| scripts.tab(canvas_tab))
            .map(|tab| effective_source(tab, surface)),
        TicketCanvasScripts::Unavailable => return Err(()),
    };
    Ok(source.map(|source| (id.to_owned(), source)))
}

fn effective_source(tab: &CanvasTabScripts, surface: CanvasSurface) -> String {
    match surface {
        CanvasSurface::Flyover => tab.flyover.as_ref().unwrap_or(&tab.page).clone(),
        _ => tab.page.clone(),
    }
}

#[cfg(test)]
mod tests {
    use aves::flow::{FlowExecutionId, FlowId};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    use super::{Tab, script};
    use hades::project::canvas::{CanvasBlock, CanvasEngine, CanvasSurface, evaluate_script};
    use hades::ticket::TicketDetail;

    #[test]
    fn archived_tabs_use_only_the_frozen_scripts_and_never_a_live_fallback() {
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let shape = json!({"id":"ticket-1","projectId":"project-1","title":"Frozen",
            "state":"active","currentStage":1,"entries":[{"stageNumber":1,
            "definition":{"stage":{"stage":{"child":{"referenced":{"flow_id":flow}},
            "gate":"flowCompletes","permissionSetIds":[]}}},"status":"running",
            "childFlowId":flow,"executionId":execution,"sessionId":null}]});
        let scripts = json!({"version":3,"flows":tab("flows-frozen"),
            "river":tab("river-frozen"),"context":tab("context-frozen")});
        let mut columns = BTreeMap::new();
        for (name, value) in [
            ("schema_version", "6".to_owned()),
            ("flow_id", flow.to_string()),
            ("execution_id", execution.to_string()),
            ("project_id", "project-1".to_owned()),
            ("ticket_id", "ticket-1".to_owned()),
            ("stage_number", "1".to_owned()),
            ("ticket_shape", shape.to_string()),
            ("capture_status", "captured".to_owned()),
            ("canvas_scripts", scripts.to_string()),
            ("slot_schemas", "{}".to_owned()),
            ("ticket_values", "{}".to_owned()),
        ] {
            columns.insert(name.into(), vec![Some(value)]);
        }
        let record = hades::project::RecordColumns {
            schema_version: Some("6".into()),
            columns,
            column_types: BTreeMap::new(),
            column_errors: BTreeMap::new(),
        };
        let detail = hades::ticket::archived_detail(record, "project-1", "Project".into(), flow, execution).unwrap();
        for (tab, expected) in [(Tab::Context, "context-frozen")] {
            assert_eq!(
                script(&detail, None, tab, CanvasSurface::Page)
                    .unwrap()
                    .unwrap()
                    .1,
                expected
            );
        }
        let missing = hades::project::canvas::CanvasSelection {
            stage_number: 2,
            kind: hades::project::canvas::CanvasSelectionKind::Flow,
        };
        assert!(script(&detail, Some(&missing), Tab::Context, CanvasSurface::Page).is_err());
    }

    #[test]
    fn raw_record_selects_effective_script_and_evaluates_columns_on_both_surfaces() {
        let source = r#"if ticket.raw_files[0].columns.x[1] != () { throw "null lost"; }
            canvas([text(ticket.display_level), text(ticket.raw_files[0].columns.x[0]),
                    text(ticket.raw_files[0].columns.x[2]), text(ticket.raw_files[0].column_errors.x)])"#;
        let tab = serde_json::json!({"page": source, "flyover": null});
        let detail: TicketDetail = serde_json::from_value(serde_json::json!({
            "view": {
                "ticket": {"id":"ticket-test", "projectId":"project-test", "title":"Test",
                    "state":"active", "currentStage":1, "entries":[{
                        "stageNumber":1, "definition":{"stage":{"stage":{
                            "child":{"interactive":{"config":{"provider":"test"}}},
                            "gate":"userOpen", "permissionSetIds":[]}}},
                        "status":"upcoming", "childFlowId":null, "executionId":null, "sessionId":null}]},
                "projectName":"Test", "gates":[null],
                "currentFact":{"kind":"waiting", "text":"waiting"},
                "record":{"level":"raw", "reason":"older", "shape":null,
                    "files":[{"schema_version":"future", "columns":{"x":["first",null,"third"]},
                        "column_types":{"x":"Utf8"}, "column_errors":{"x":"unsupported"}}],
                    "commits":[], "scripts":null}},
            "stages":null, "commits":[], "current_fields":null,
            "current_scripts":{"version":4,"context":tab}
        }))
        .unwrap();
        for surface in [CanvasSurface::Page, CanvasSurface::Flyover] {
            let (id, source) = script(&detail, None, Tab::Context, surface)
                .unwrap()
                .unwrap();
            let builtins = detail.canvas_builtins(surface, 600.0, None);
            assert!(builtins.ticket.title.is_none());
            assert!(builtins.ticket.fields.is_none());
            assert!(builtins.ticket.stages.is_none());
            let blocks = evaluate_script(&CanvasEngine::new(), &id, &source, &builtins).unwrap();
            assert_eq!(
                blocks,
                vec![
                    CanvasBlock::Text { text: "raw".into() },
                    CanvasBlock::Text { text: "first".into() },
                    CanvasBlock::Text { text: "third".into() },
                    CanvasBlock::Text {
                        text: "unsupported".into()
                    }
                ]
            );
        }
    }

    fn tab(page: &str) -> Value {
        json!({"page": page, "flyover": null})
    }

    /// A ticket whose only stage has one recorded execution, with `captured` as its raw capture.
    fn raw_detail(captured: &str, live: Value) -> TicketDetail {
        let flow = "00000000-0000-0000-0000-0000000000f1";
        let execution = "00000000-0000-0000-0000-0000000000e1";
        serde_json::from_value(json!({
            "view": {
                "ticket": {"id":"ticket-test", "projectId":"project-test", "title":"Test",
                    "state":"active", "currentStage":1, "entries":[{
                        "stageNumber":1,
                        "definition":{"stage":{"stage":{
                            "child":{"interactive":{"config":{"provider":"test"}}},
                            "gate":"userOpen", "permissionSetIds":[]}}},
                        "status":"upcoming", "childFlowId":flow, "executionId":execution, "sessionId":null}]},
                "projectName":"Test", "gates":[null],
                "currentFact":{"kind":"waiting", "text":"waiting"},
                "record":{"level":"raw", "reason":"older", "shape":null,
                    "files":[{"schema_version":"5",
                        "columns":{"flow_id":[flow], "execution_id":[execution],
                            "capture_status":["captured"], "canvas_scripts":[captured]},
                        "column_types":{}, "column_errors":{}}],
                    "commits":[], "scripts":null}},
            "stages":null, "commits":[], "current_fields":null, "current_scripts":live
        }))
        .unwrap()
    }

    #[test]
    fn recorded_capture_selects_its_own_version_script_never_live() {
        let live = json!({"version": 4, "context": tab("live")});
        let archived = json!({
            "version": 2, "flows": tab("archived"), "river": tab("archived"),
            "context": tab("archived"), "terrain": tab("archived")
        })
        .to_string();
        let archived_v3 = json!({
            "version": 3, "flows": tab("v3"), "river": tab("v3"), "context": tab("v3")
        })
        .to_string();
        let current = json!({"version": 4, "context": tab("current")}).to_string();
        for (captured, expected) in [(archived, "archived"), (archived_v3, "v3"), (current, "current")] {
            let detail = raw_detail(&captured, live.clone());
            assert_eq!(
                script(&detail, None, Tab::Context, CanvasSurface::Page),
                Ok(Some(("context.page".to_owned(), expected.to_owned())))
            );
        }
    }
}
