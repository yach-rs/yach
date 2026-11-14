use crate::project::canvas::{CanvasSelection, CanvasSurface};
use crate::project::{CanvasTab, CanvasTabScripts};
use crate::ticket::{TicketCanvasScripts, TicketDetail};

use super::page::Tab;

/// Resolve the selected record's script without substituting live scripts for missing captures.
pub(super) fn script(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    tab: Tab,
    surface: CanvasSurface,
) -> Result<Option<(String, String)>, ()> {
    let (canvas_tab, id) = match tab {
        Tab::Flows => (CanvasTab::Flows, "flows.page"),
        Tab::River => (CanvasTab::River, "river.page"),
        Tab::Context => (CanvasTab::Context, "context.page"),
        // Terrain is native (no canvas script), so it resolves to no script.
        Tab::Terrain => return Ok(None),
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
    use crate::project::canvas::{CanvasBlock, CanvasEngine, CanvasSurface, evaluate_script};
    use crate::ticket::TicketDetail;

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
        let record = crate::project::RecordColumns {
            schema_version: Some("6".into()),
            columns,
            column_types: BTreeMap::new(),
            column_errors: BTreeMap::new(),
        };
        let detail = crate::ticket::archived_detail(record, "project-1", "Project".into(), flow, execution).unwrap();
        for (tab, expected) in [
            (Tab::Flows, "flows-frozen"),
            (Tab::River, "river-frozen"),
            (Tab::Context, "context-frozen"),
        ] {
            assert_eq!(
                script(&detail, None, tab, CanvasSurface::Page)
                    .unwrap()
                    .unwrap()
                    .1,
                expected
            );
        }
        let missing = crate::project::canvas::CanvasSelection {
            stage_number: 2,
            kind: crate::project::canvas::CanvasSelectionKind::Flow,
        };
        assert!(script(&detail, Some(&missing), Tab::Flows, CanvasSurface::Page).is_err());
        assert!(
            script(&detail, None, Tab::Terrain, CanvasSurface::Page)
                .unwrap()
                .is_none()
        );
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
                            "gate":"flowCompletesWithApproval", "permissionSetIds":[]}}},
                        "status":"upcoming", "childFlowId":null, "executionId":null, "sessionId":null}]},
                "projectName":"Test", "gates":[null],
                "currentFact":{"kind":"waiting", "text":"Waiting"},
                "record":{"level":"raw", "reason":"older", "shape":null,
                    "files":[{"schema_version":"future", "columns":{"x":["first",null,"third"]},
                        "column_types":{"x":"Utf8"}, "column_errors":{"x":"unsupported"}}],
                    "commits":[], "scripts":null}},
            "stages":null, "commits":[], "current_fields":null,
            "current_scripts":{"version":3,"flows":tab,"river":tab,"context":tab}
        }))
        .unwrap();
        for surface in [CanvasSurface::Page, CanvasSurface::Flyover] {
            let (id, source) = script(&detail, None, Tab::Flows, surface).unwrap().unwrap();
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
                            "gate":"flowCompletesWithApproval", "permissionSetIds":[]}}},
                        "status":"upcoming", "childFlowId":flow, "executionId":execution, "sessionId":null}]},
                "projectName":"Test", "gates":[null],
                "currentFact":{"kind":"waiting", "text":"Waiting"},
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
        let live = json!({"version": 3, "flows": tab("live"), "river": tab("live"), "context": tab("live")});
        let archived = json!({
            "version": 2, "flows": tab("archived"), "river": tab("archived"),
            "context": tab("archived"), "terrain": tab("archived")
        })
        .to_string();
        let current = json!({
            "version": 3, "flows": tab("current"), "river": tab("current"), "context": tab("current")
        })
        .to_string();
        for (captured, expected) in [(archived, "archived"), (current, "current")] {
            let detail = raw_detail(&captured, live.clone());
            assert_eq!(
                script(&detail, None, Tab::Flows, CanvasSurface::Page),
                Ok(Some(("flows.page".to_owned(), expected.to_owned())))
            );
        }
    }
}
