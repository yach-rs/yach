use crate::project::canvas::{CanvasSelection, CanvasSurface};
use crate::{
    project::ProjectCanvasScripts,
    ticket::{TicketCanvasScripts, TicketDetail},
};

use super::page::Tab;

/// Resolve the selected record's script without substituting live scripts for missing captures.
pub(super) fn script(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    tab: Tab,
    surface: CanvasSurface,
) -> Result<Option<(String, String)>, ()> {
    let scripts = match detail.canvas_scripts(selected) {
        TicketCanvasScripts::Current(scripts) | TicketCanvasScripts::Captured(scripts) => scripts.cloned(),
        TicketCanvasScripts::RawCapture(scripts) => *scripts,
        TicketCanvasScripts::Unavailable => return Err(()),
    };
    Ok(scripts.as_ref().map(|scripts: &ProjectCanvasScripts| {
        let (id, tab) = match tab {
            Tab::Flows => ("flows.page", &scripts.flows),
            Tab::River => ("river.page", &scripts.river),
            Tab::Context => ("context.page", &scripts.context),
            Tab::Terrain => ("terrain.page", &scripts.terrain),
        };
        let script = match surface {
            CanvasSurface::Flyover => tab.flyover.as_ref().unwrap_or(&tab.page),
            _ => &tab.page,
        };
        (id.to_owned(), script.clone())
    }))
}

#[cfg(test)]
mod tests {
    use super::{Tab, script};
    use crate::project::canvas::{CanvasBlock, CanvasEngine, CanvasSurface, evaluate_script};
    use crate::ticket::TicketDetail;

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
            "current_scripts":{"version":1,"flows":tab,"river":tab,"context":tab,"terrain":tab}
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
}
