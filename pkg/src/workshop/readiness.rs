//! Read-only prerequisite checks for a Workshop intent.

use async_trait::async_trait;
use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{
    CronTriggerConfig, FlowExecutionId, GetExecutionDetailInput, GraphNode, dispatch_get_execution_detail,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use serde_json::{Value, json};
use uuid::Uuid;

use super::actor::Actor;
use super::types::{
    MissingInput, ReadinessCheck, ReadinessReport, RoomPayload, TrialBaseline, TrialSource, WorkshopError, WorkshopRoom,
};
use crate::project::knowledge_summary::read_knowledge_summary;
use crate::publishing::{CheckProviderSettingsInput, dispatch_check_provider_settings};
use crate::utils::database::open_local_db;

const READ_INTENT: &str = include_str!("queries/read_readiness_intent.sql");

/// Cross-domain observations are kept separate from intent persistence.
#[async_trait]
pub(super) trait ReadinessRuntime: Sync {
    async fn publication(&self, provider: &str, settings: Value) -> Option<Result<(), Option<String>>>;
    async fn knowledge(&self) -> Option<(Vec<String>, bool)>;
    async fn machine(&self, machine: &MachineIssuerId) -> bool;
    async fn baseline(&self, baseline: &TrialBaseline) -> bool;
}

struct BusReadiness<'a>(&'a BusRpcContext);

#[async_trait]
impl ReadinessRuntime for BusReadiness<'_> {
    async fn publication(&self, provider: &str, settings: Value) -> Option<Result<(), Option<String>>> {
        let result = dispatch_check_provider_settings(
            self.0,
            CheckProviderSettingsInput {
                provider: provider.to_owned(),
                settings,
            },
        )
        .await
        .ok()?;
        Some(if result.valid { Ok(()) } else { Err(result.error) })
    }

    async fn knowledge(&self) -> Option<(Vec<String>, bool)> {
        let summary = read_knowledge_summary(self.0).await.ok()?;
        Some((
            summary
                .documents
                .into_iter()
                .map(|document| document.backend_id)
                .collect(),
            summary.possibly_truncated,
        ))
    }

    async fn machine(&self, machine: &MachineIssuerId) -> bool {
        let Ok(output) = dispatch_read_machine_status(self.0, ReadMachineStatusInput {}).await else {
            return false;
        };
        let machine = machine.to_string();
        output
            .status
            .peers
            .admitted_remote_machines
            .iter()
            .any(|peer| peer == &machine)
    }

    async fn baseline(&self, baseline: &TrialBaseline) -> bool {
        let Ok(id) = Uuid::parse_str(&baseline.execution_id) else {
            return false;
        };
        dispatch_get_execution_detail(
            self.0,
            GetExecutionDetailInput {
                execution_id: FlowExecutionId(id),
            },
        )
        .await
        .is_ok_and(|result| result.detail.execution.flow_id == baseline.flow_id)
    }
}

impl Actor {
    pub(super) async fn check_readiness(
        &self,
        intent_id: &str,
        payload: RoomPayload,
        source: Option<TrialSource>,
        baseline: Option<TrialBaseline>,
    ) -> Result<ReadinessReport, WorkshopError> {
        self.check_readiness_with(&BusReadiness(&self.bus_context), intent_id, payload, source, baseline)
            .await
    }

    pub(super) async fn check_readiness_with(
        &self,
        runtime: &dyn ReadinessRuntime,
        intent_id: &str,
        payload: RoomPayload,
        _source: Option<TrialSource>,
        baseline: Option<TrialBaseline>,
    ) -> Result<ReadinessReport, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(READ_INTENT, (intent_id,)).await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        let room = WorkshopRoom::from_db(&row.get::<String>(0)?)?;
        drop(rows);
        if room != payload.room() {
            return Err(WorkshopError::InvalidInput);
        }
        let report = evaluate(runtime, payload, baseline.as_ref()).await;
        let json = serde_json::to_string(&report)?;
        self.advance_intent_with_readiness(intent_id, &json).await?;
        Ok(report)
    }
}

async fn evaluate(
    runtime: &dyn ReadinessRuntime,
    payload: RoomPayload,
    baseline: Option<&TrialBaseline>,
) -> ReadinessReport {
    let mut report = ReadinessReport {
        satisfied: Vec::new(),
        missing: Vec::new(),
    };
    match payload {
        RoomPayload::Stages(payload) => check_graph(&mut report, &payload.child.graph.root),
        RoomPayload::Tasks(payload) => {
            check_graph(&mut report, &payload.definition.graph.root);
            if serde_json::from_value::<CronTriggerConfig>(json!({"cron": payload.schedule})).is_ok() {
                report.satisfied.push(ReadinessCheck::Schedule);
            } else {
                report.missing.push(MissingInput::Schedule);
            }
        }
        RoomPayload::Publication(payload) => match runtime
            .publication(&payload.provider, payload.settings)
            .await
        {
            Some(Ok(())) => report.satisfied.push(ReadinessCheck::PublicationSettings),
            Some(Err(detail)) => report
                .missing
                .push(MissingInput::PublicationSettings { detail }),
            None => report
                .missing
                .push(MissingInput::PublicationSettings { detail: None }),
        },
        RoomPayload::Context(payload) => match runtime.knowledge().await {
            Some((ids, truncated)) => {
                for id in payload.knowledge_ids {
                    if ids.contains(&id) {
                        report.satisfied.push(ReadinessCheck::Knowledge { id });
                    } else if truncated {
                        report.missing.push(MissingInput::KnowledgeUnavailable);
                    } else {
                        report.missing.push(MissingInput::Knowledge { id });
                    }
                }
            }
            None => report.missing.push(MissingInput::KnowledgeUnavailable),
        },
        RoomPayload::Terrain(payload) => {
            if runtime.machine(&payload.machine).await {
                report.satisfied.push(ReadinessCheck::Machine);
            } else {
                report.missing.push(MissingInput::Machine);
            }
        }
    }
    if let Some(baseline) = baseline {
        if runtime.baseline(baseline).await {
            report.satisfied.push(ReadinessCheck::Baseline);
        } else {
            report.missing.push(MissingInput::BaselineUnavailable);
        }
    }
    report
}

fn check_graph(report: &mut ReadinessReport, root: &GraphNode) {
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        match node {
            GraphNode::Leaf { .. } => {
                report.satisfied.push(ReadinessCheck::Definition);
                return;
            }
            GraphNode::AlwaysSucceed { child } => nodes.push(child),
            GraphNode::Sequence { children }
            | GraphNode::Selector { children }
            | GraphNode::Fallback { children }
            | GraphNode::Parallel { children, .. } => nodes.extend(children),
        }
    }
    report.missing.push(MissingInput::Definition);
}
