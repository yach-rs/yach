use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

use super::actor::Actor;
use super::canvas::{
    CURRENT_CANVAS_VERSION, CanvasBuiltins, CanvasCheckContext, CanvasEngine, CanvasErrorReason, CanvasScript,
    CanvasScriptSet, CanvasSlotValue, CanvasSurface, ProjectCanvasContext, check_script_set, upgrade_script_set,
};
use super::messages::ProjectResponse;
use super::types::ProjectError;
use crate::application_ui::labels::canvas as labels;
use crate::ticket::{Ticket, canvas_fields};
use crate::utils::database::open_local_db;

const WRITE_SCRIPTS: &str = include_str!("queries/write_canvas_scripts.sql");
const READ_SCRIPTS: &str = include_str!("queries/read_canvas_scripts.sql");

pub(super) type TicketCanvasCapture = (Ticket, BTreeMap<String, Value>);

/// Scripts for one tab; a missing flyover uses its page script.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CanvasTabScripts {
    pub page: String,
    pub flyover: Option<String>,
}

/// Complete replacement for ticket and project canvas scripts.
///
/// Unknown fields are rejected so archived shapes cannot silently drop removed scripts.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCanvasScripts {
    pub version: i64,
    pub flows: CanvasTabScripts,
    pub river: CanvasTabScripts,
    pub context: CanvasTabScripts,
    #[serde(default)]
    pub project_now: Option<String>,
    #[serde(default)]
    pub project_river: Option<String>,
    #[serde(default)]
    pub project_context: Option<String>,
    #[serde(default)]
    pub project_flyover_bodies: ProjectFlyoverBodies,
}

/// Archived version-2 capture payload, decoded only to keep its identity and fields; never live state.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedProjectCanvasScriptsV2 {
    pub version: i64,
    pub flows: CanvasTabScripts,
    pub river: CanvasTabScripts,
    pub context: CanvasTabScripts,
    pub terrain: CanvasTabScripts,
    #[serde(default)]
    pub project_now: Option<String>,
    #[serde(default)]
    pub project_river: Option<String>,
    #[serde(default)]
    pub project_context: Option<String>,
    #[serde(default)]
    pub project_terrain: Option<String>,
    #[serde(default)]
    pub project_flyover: Option<String>,
}

/// A recorded capture, decoded by the version it was written under; never upgraded or reinterpreted.
#[derive(Clone, Debug, Serialize, specta::Type, schemars::JsonSchema)]
#[serde(untagged)]
pub enum CapturedCanvasScripts {
    V2(ArchivedProjectCanvasScriptsV2),
    V3(ProjectCanvasScripts),
}

/// Version written by archived captures; the live contract is `CURRENT_CANVAS_VERSION`.
const ARCHIVED_CAPTURE_VERSION: i64 = 2;

impl CapturedCanvasScripts {
    /// Decodes a recorded payload; versions other than the two archived contracts yield `None`.
    pub(crate) fn from_recorded(source: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(source).ok()?;
        Self::from_value(value).ok()
    }

    /// Common tab scripts; Now has none and the removed Terrain canvas is never revived.
    pub(crate) fn tab(&self, tab: CanvasTab) -> Option<&CanvasTabScripts> {
        let (flows, river, context) = match self {
            Self::V2(archived) => (&archived.flows, &archived.river, &archived.context),
            Self::V3(current) => (&current.flows, &current.river, &current.context),
        };
        match tab {
            CanvasTab::Flows => Some(flows),
            CanvasTab::River => Some(river),
            CanvasTab::Context => Some(context),
            CanvasTab::Now => None,
        }
    }

    fn from_value(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let version = value.get("version").and_then(serde_json::Value::as_i64);
        match version {
            Some(ARCHIVED_CAPTURE_VERSION) => serde_json::from_value(value).map(Self::V2),
            Some(CURRENT_CANVAS_VERSION) => serde_json::from_value(value).map(Self::V3),
            _ => Err(<serde_json::Error as serde::de::Error>::invalid_value(
                serde::de::Unexpected::Signed(version.unwrap_or_default()),
                &"a recorded canvas script version",
            )),
        }
    }
}

impl<'de> Deserialize<'de> for CapturedCanvasScripts {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        Self::from_value(value).map_err(<D::Error as serde::de::Error>::custom)
    }
}

/// Native flyover sections that may host an optional canvas body.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectFlyoverSection {
    Readiness,
    Changes,
    Actors,
    Tasks,
}

impl ProjectFlyoverSection {
    pub(super) const ALL: [Self; 4] = [Self::Readiness, Self::Changes, Self::Actors, Self::Tasks];

    /// Stable script identity for validation messages.
    pub(super) const fn script_id(self) -> &'static str {
        match self {
            Self::Readiness => "project.flyover.readiness",
            Self::Changes => "project.flyover.changes",
            Self::Actors => "project.flyover.actors",
            Self::Tasks => "project.flyover.tasks",
        }
    }
}

/// Optional canvas bodies for the four scripted project flyover sections.
#[derive(Clone, Debug, Default, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFlyoverBodies {
    pub readiness: Option<String>,
    pub changes: Option<String>,
    pub actors: Option<String>,
    pub tasks: Option<String>,
}

impl ProjectFlyoverBodies {
    /// The body script stored for one section, if any.
    pub(super) fn field(&self, section: ProjectFlyoverSection) -> &Option<String> {
        match section {
            ProjectFlyoverSection::Readiness => &self.readiness,
            ProjectFlyoverSection::Changes => &self.changes,
            ProjectFlyoverSection::Actors => &self.actors,
            ProjectFlyoverSection::Tasks => &self.tasks,
        }
    }

    fn has_any(&self) -> bool {
        ProjectFlyoverSection::ALL
            .into_iter()
            .any(|section| self.field(section).is_some())
    }
}

/// Stable tab identity independent of translated labels.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTab {
    Now,
    Flows,
    River,
    Context,
}

/// Requested rendering surface.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScriptSurface {
    Page,
    Flyover,
    ProjectPage,
    ProjectFlyover { section: ProjectFlyoverSection },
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

/// Representative project facts used to validate project-scope scripts.
pub(super) struct ProjectScriptCheckContext {
    pub(super) project: ProjectCanvasContext,
}

impl ProjectCanvasScripts {
    /// Common tab scripts; Now has none and the removed Terrain canvas is never revived.
    pub(crate) fn tab(&self, tab: CanvasTab) -> Option<&CanvasTabScripts> {
        match tab {
            CanvasTab::Flows => Some(&self.flows),
            CanvasTab::River => Some(&self.river),
            CanvasTab::Context => Some(&self.context),
            CanvasTab::Now => None,
        }
    }

    pub(super) fn has_project_scripts(&self) -> bool {
        self.project_now.is_some()
            || self.project_river.is_some()
            || self.project_context.is_some()
            || self.project_flyover_bodies.has_any()
    }

    fn tabs(&self) -> [(&str, &CanvasTabScripts); 3] {
        [
            ("flows", &self.flows),
            ("river", &self.river),
            ("context", &self.context),
        ]
    }

    /// Accepts only the current live contract; archived versions are refused, never reinterpreted.
    pub(crate) fn upgrade(&self) -> Result<(), ProjectError> {
        upgrade_script_set(CanvasScriptSet {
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
        if self.version != CURRENT_CANVAS_VERSION {
            return Err(ProjectError::CanvasRefused {
                script: String::new(),
                context: labels::VERSION_CHECK_CONTEXT.to_owned(),
                line: None,
                column: None,
                reason: Box::new(CanvasErrorReason::InvalidVersion),
            });
        }
        Ok(())
    }

    fn check(
        &self,
        builtins: &CanvasBuiltins,
        project: Option<&ProjectScriptCheckContext>,
        context: &str,
    ) -> Result<(), ProjectError> {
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
        let mut project_sources: Vec<(&str, &Option<String>, CanvasSurface)> = vec![
            ("project_now.page", &self.project_now, CanvasSurface::Page),
            ("project_river.page", &self.project_river, CanvasSurface::Page),
            ("project_context.page", &self.project_context, CanvasSurface::Page),
        ];
        project_sources.extend(ProjectFlyoverSection::ALL.map(|section| {
            (
                section.script_id(),
                self.project_flyover_bodies.field(section),
                CanvasSurface::Flyover,
            )
        }));
        for (id, source, surface) in project_sources {
            let Some(source) = source else { continue };
            if source.trim().is_empty() {
                return Err(ProjectError::CanvasRefused {
                    script: id.to_owned(),
                    context: context.to_owned(),
                    line: None,
                    column: None,
                    reason: Box::new(CanvasErrorReason::ScriptRequired),
                });
            }
            let project = project.ok_or_else(|| ProjectError::CanvasRefused {
                script: id.to_owned(),
                context: context.to_owned(),
                line: None,
                column: None,
                reason: Box::new(CanvasErrorReason::Interpreter(
                    labels::PROJECT_CHECK_UNAVAILABLE.to_owned(),
                )),
            })?;
            let input = CanvasBuiltins::for_project(project.project.clone(), surface, builtins.ticket.width);
            let set = CanvasScriptSet {
                version: self.version,
                scripts: vec![CanvasScript {
                    id: id.to_owned(),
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
        Ok(())
    }
}

/// Reads the effective whole script set using the normal override order; archived versions are refused.
pub(super) async fn read_resolved_scripts(
    config_dir: &Path,
    project_id: &str,
) -> Result<Option<ProjectCanvasScripts>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(READ_SCRIPTS, (project_id,)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let scripts: ProjectCanvasScripts = serde_json::from_str(&row.get::<String>(0)?)?;
    scripts.upgrade()?;
    Ok(Some(scripts))
}

impl Actor {
    pub(super) async fn upload_canvas_scripts(
        &self,
        project_id: Option<String>,
        scripts: ProjectCanvasScripts,
        capture: Option<TicketCanvasCapture>,
        project_context: Option<ProjectCanvasContext>,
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
        let project = project_context.map(|project| ProjectScriptCheckContext { project });
        tokio::task::spawn_blocking(move || checked.check(&builtins, project.as_ref(), &context))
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
        let source = match surface {
            ScriptSurface::ProjectFlyover { section } => scripts.project_flyover_bodies.field(section).clone(),
            ScriptSurface::ProjectPage => match tab {
                CanvasTab::Now => scripts.project_now,
                CanvasTab::River => scripts.project_river,
                CanvasTab::Context => scripts.project_context,
                CanvasTab::Flows => None,
            },
            ScriptSurface::Page | ScriptSurface::Flyover => {
                let tab = match tab {
                    CanvasTab::Now => None,
                    CanvasTab::Flows => Some(scripts.flows),
                    CanvasTab::River => Some(scripts.river),
                    CanvasTab::Context => Some(scripts.context),
                };
                tab.map(|tab| match surface {
                    ScriptSurface::Page => tab.page,
                    _ => tab.flyover.unwrap_or(tab.page),
                })
            }
        };
        let Some(source) = source else {
            return Ok(ProjectResponse::CanvasScriptResolved {
                result: ResolvedCanvasScript::NoScript,
            });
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

#[cfg(test)]
mod tests {
    use super::{CapturedCanvasScripts, ProjectCanvasScripts, ProjectFlyoverSection, ScriptSurface};

    fn archived_v2_json() -> serde_json::Value {
        let tab = serde_json::json!({"page": "canvas([])", "flyover": null});
        serde_json::json!({
            "version": 2, "flows": tab, "river": tab, "context": tab, "terrain": tab,
            "projectFlyover": "canvas([])"
        })
    }

    #[test]
    fn archived_v2_decodes_with_its_own_identity() {
        let Some(CapturedCanvasScripts::V2(archived)) =
            CapturedCanvasScripts::from_recorded(&archived_v2_json().to_string())
        else {
            panic!("archived v2 must decode as v2");
        };
        assert_eq!(archived.version, 2);
        assert_eq!(archived.terrain.page, "canvas([])");
        assert_eq!(archived.project_flyover.as_deref(), Some("canvas([])"));
        assert!(archived.project_terrain.is_none());
    }

    #[test]
    fn live_reader_refuses_archived_v2_instead_of_dropping_fields() {
        assert!(serde_json::from_value::<ProjectCanvasScripts>(archived_v2_json()).is_err());
        let mut current = archived_v2_json();
        current["version"] = serde_json::json!(2);
        for removed in ["terrain", "projectFlyover"] {
            current.as_object_mut().unwrap().remove(removed);
        }
        let scripts: ProjectCanvasScripts = serde_json::from_value(current).unwrap();
        assert!(scripts.upgrade().is_err());
    }

    #[test]
    fn current_v3_reads_named_flyover_bodies() {
        let tab = serde_json::json!({"page": "canvas([])", "flyover": null});
        let scripts: ProjectCanvasScripts = serde_json::from_value(serde_json::json!({
            "version": 3, "flows": tab, "river": tab, "context": tab,
            "projectFlyoverBodies": {"readiness": "canvas([])"}
        }))
        .unwrap();
        scripts.upgrade().unwrap();
        assert_eq!(scripts.version, 3);
        assert!(
            scripts
                .project_flyover_bodies
                .field(ProjectFlyoverSection::Readiness)
                .is_some()
        );
        assert!(
            scripts
                .project_flyover_bodies
                .field(ProjectFlyoverSection::Tasks)
                .is_none()
        );
        assert!(scripts.has_project_scripts());
    }

    #[test]
    fn absent_flyover_bodies_mean_no_project_scripts() {
        let tab = serde_json::json!({"page": "canvas([])", "flyover": null});
        let scripts: ProjectCanvasScripts = serde_json::from_value(serde_json::json!({
            "version": 3, "flows": tab, "river": tab, "context": tab
        }))
        .unwrap();
        assert!(!scripts.has_project_scripts());
    }

    #[test]
    fn flyover_surface_names_its_section() {
        let surface = serde_json::to_value(ScriptSurface::ProjectFlyover {
            section: ProjectFlyoverSection::Tasks,
        })
        .unwrap();
        assert_eq!(surface, serde_json::json!({"project_flyover": {"section": "tasks"}}));
    }
}
