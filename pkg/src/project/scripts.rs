use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

use super::actor::Actor;
use super::canvas::{
    CanvasBuiltins, CanvasCheckContext, CanvasEngine, CanvasErrorReason, CanvasScript, CanvasScriptSet,
    CanvasSlotValue, CanvasSurface, check_script_set, upgrade_script_set,
};
use super::messages::ProjectResponse;
use super::types::ProjectError;
use crate::application_ui::labels::canvas as labels;
use crate::ticket::{Ticket, canvas_fields};
use crate::utils::database::open_local_db;

const WRITE_SCRIPTS: &str = include_str!("queries/write_canvas_scripts.sql");
const READ_SCRIPTS: &str = include_str!("queries/read_canvas_scripts.sql");

/// Scripts for one tab; a missing flyover uses its page script.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CanvasTabScripts {
    pub page: String,
    pub flyover: Option<String>,
}

/// Complete replacement for the four ticket tabs.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCanvasScripts {
    pub version: i64,
    pub flows: CanvasTabScripts,
    pub river: CanvasTabScripts,
    pub context: CanvasTabScripts,
    pub terrain: CanvasTabScripts,
}

/// Stable tab identity independent of translated labels.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTab {
    Flows,
    River,
    Context,
    Terrain,
}

/// Requested rendering surface.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScriptSurface {
    Page,
    Flyover,
}

/// A resolved script or an explicit absence of layout.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ResolvedCanvasScript {
    Script {
        source: String,
        version: i64,
        surface: ScriptSurface,
        width: f64,
    },
    NoScript,
}

impl ProjectCanvasScripts {
    fn tabs(&self) -> [(&str, &CanvasTabScripts); 4] {
        [
            ("flows", &self.flows),
            ("river", &self.river),
            ("context", &self.context),
            ("terrain", &self.terrain),
        ]
    }

    pub(crate) fn upgrade(&mut self) -> Result<(), ProjectError> {
        let upgraded = upgrade_script_set(CanvasScriptSet {
            version: self.version,
            scripts: Vec::new(),
        })
        .map_err(|error| ProjectError::CanvasRefused {
            script: error.script,
            context: labels::VERSION_CHECK_CONTEXT.to_owned(),
            line: error.line,
            column: error.column,
            reason: Box::new(error.reason),
        })?;
        self.version = upgraded.version;
        Ok(())
    }

    fn check(&self, builtins: &CanvasBuiltins, context: &str) -> Result<(), ProjectError> {
        let engine = CanvasEngine::new();
        for (tab, scripts) in self.tabs() {
            for (surface, source) in [
                (CanvasSurface::Page, Some(&scripts.page)),
                (CanvasSurface::Flyover, scripts.flyover.as_ref()),
            ] {
                let Some(source) = source else { continue };
                let id = [
                    tab,
                    match surface {
                        CanvasSurface::Page => ".page",
                        CanvasSurface::Flyover => ".flyover",
                    },
                ]
                .concat();
                if source.trim().is_empty() {
                    return Err(ProjectError::CanvasRefused {
                        script: id,
                        context: context.to_owned(),
                        line: None,
                        column: None,
                        reason: Box::new(CanvasErrorReason::ScriptRequired),
                    });
                }
                let mut input = builtins.clone();
                input.ticket.surface = surface;
                let set = CanvasScriptSet {
                    version: self.version,
                    scripts: vec![CanvasScript {
                        id,
                        source: source.clone(),
                    }],
                };
                let check = CanvasCheckContext {
                    name: context.to_owned(),
                    builtins: input,
                };
                check_script_set(&engine, &set, &check).map_err(|error| ProjectError::CanvasRefused {
                    script: error.script,
                    context: error.context,
                    line: error.line,
                    column: error.column,
                    reason: error.reason,
                })?;
            }
        }
        Ok(())
    }
}

/// Reads and upgrades the effective whole script set using the normal override order.
pub(super) async fn read_resolved_scripts(
    config_dir: &Path,
    project_id: &str,
) -> Result<Option<ProjectCanvasScripts>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(READ_SCRIPTS, (project_id,)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let mut scripts: ProjectCanvasScripts = serde_json::from_str(&row.get::<String>(0)?)?;
    scripts.upgrade()?;
    Ok(Some(scripts))
}

impl Actor {
    pub(super) async fn upload_canvas_scripts(
        &self,
        project_id: Option<String>,
        mut scripts: ProjectCanvasScripts,
        capture: Option<(Ticket, BTreeMap<String, Value>)>,
    ) -> Result<ProjectResponse, ProjectError> {
        scripts.upgrade()?;
        let mut builtins = CanvasBuiltins::representative();
        let context = if let Some(id) = project_id.as_ref() {
            let project = self.load_project(id).await?.ok_or(ProjectError::NotFound)?;
            builtins.ticket.project_id = Some(project.id);
            builtins.ticket.project_name = Some(project.name);
            let ProjectResponse::ProjectSlotDefinitionsListed { definitions } =
                self.list_slot_definitions(id.clone()).await?
            else {
                unreachable!()
            };
            if let Some((ticket, values)) = capture.as_ref() {
                builtins.ticket.title = Some(ticket.title.clone());
                builtins.ticket.fields = Some(canvas_fields(&definitions, values.clone())?);
                labels::ticket_check_context(&ticket.id.0)
            } else {
                builtins.ticket.fields = Some(
                    definitions
                        .into_iter()
                        .filter_map(|definition| {
                            definition
                                .schema
                                .get("default")
                                .cloned()
                                .map(|value| CanvasSlotValue {
                                    name: definition.name,
                                    schema: definition.schema,
                                    value,
                                })
                        })
                        .collect(),
                );
                labels::PROJECT_CHECK_CONTEXT.to_owned()
            }
        } else {
            labels::GLOBAL_CHECK_CONTEXT.to_owned()
        };
        let checked = scripts.clone();
        tokio::task::spawn_blocking(move || checked.check(&builtins, &context))
            .await
            .map_err(super::workspace::WorkspaceError::JobRecordWorker)??;
        let json = serde_json::to_string(&scripts)?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(WRITE_SCRIPTS, (project_id.as_deref().unwrap_or(""), json))
            .await?;
        Ok(if capture.is_some() {
            ProjectResponse::TicketCanvasScriptsUploaded
        } else if project_id.is_some() {
            ProjectResponse::ProjectCanvasScriptsUploaded
        } else {
            ProjectResponse::GlobalCanvasScriptsUploaded
        })
    }

    pub(super) async fn resolve_canvas_script(
        &self,
        project_id: Option<String>,
        tab: CanvasTab,
        surface: ScriptSurface,
        width: f64,
    ) -> Result<ProjectResponse, ProjectError> {
        if let Some(id) = project_id.as_ref()
            && self.load_project(id).await?.is_none()
        {
            return Err(ProjectError::NotFound);
        }
        let Some(scripts) = read_resolved_scripts(&self.config_dir, project_id.as_deref().unwrap_or("")).await? else {
            return Ok(ProjectResponse::CanvasScriptResolved {
                result: ResolvedCanvasScript::NoScript,
            });
        };
        let tab = match tab {
            CanvasTab::Flows => scripts.flows,
            CanvasTab::River => scripts.river,
            CanvasTab::Context => scripts.context,
            CanvasTab::Terrain => scripts.terrain,
        };
        let source = match surface {
            ScriptSurface::Page => tab.page,
            ScriptSurface::Flyover => tab.flyover.unwrap_or(tab.page),
        };
        Ok(ProjectResponse::CanvasScriptResolved {
            result: ResolvedCanvasScript::Script {
                source,
                version: scripts.version,
                surface,
                width,
            },
        })
    }
}
