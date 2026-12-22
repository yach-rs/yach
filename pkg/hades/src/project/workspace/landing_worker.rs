use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use aves::bus::BusRpcContext;
use aves::flow::{
    FlowExecutionId, FlowId, ListFlowTriggersInput, UpdateFlowTriggerInput, dispatch_list_flow_triggers,
    dispatch_update_flow_trigger,
};
use tokio::sync::mpsc;

use super::hook::YachWorkspaceHook;
use super::hook_landing::ExecutionLandingRequest;
use super::task_capture::{CaptureItem, CaptureOutcome, process_capture};
use crate::project::delegation::launch::publish_terminal_result;
use crate::project::delegation::{authorized_controllers, terminal_pending};

/// Work whose admission order determines the workspace's final identity.
pub(crate) enum LandingWork {
    Capture(CaptureItem),
    Landing(ExecutionLandingRequest),
    Release {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        queued_at: Instant,
        reply:
            tokio::sync::oneshot::Sender<Result<crate::project::messages::LandedReleaseStatus, super::WorkspaceError>>,
    },
    Publication(uuid::Uuid),
    ReconcileChanges,
}

/// Serializes landing decisions off the Project actor while retaining periodic expiry maintenance.
pub(crate) async fn run_landing_worker_with_results(
    hook: Arc<YachWorkspaceHook>,
    mut requests: mpsc::UnboundedReceiver<LandingWork>,
    sender: mpsc::WeakUnboundedSender<LandingWork>,
    mut task_disables: mpsc::Receiver<(FlowId, String)>,
    bus: BusRpcContext,
    config_dir: PathBuf,
    removal: Option<crate::project::removal::RemovalWorker>,
) {
    if let Err(error) = hook.reconcile_execution_effects().await {
        tracing::warn!(%error, "execution-chain startup reconciliation deferred");
    }
    if let Err(error) = hook.reconcile_change_registrations().await {
        tracing::warn!(%error, "change registration startup reconciliation deferred");
    }
    if let Err(error) = hook.reconcile_received_registrations().await {
        tracing::warn!(%error, "received review startup reconciliation deferred");
    }
    if let Err(error) = super::preserved::sweep::sweep(&config_dir, hook.settings()).await {
        tracing::warn!(%error, "preserved source startup recovery deferred");
    }
    hook.release_landed_executions().await;
    let mut maintenance = tokio::time::interval(std::time::Duration::from_secs(3600));
    let mut retry = tokio::time::interval(std::time::Duration::from_secs(30));
    maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            Some((flow_id, trigger_id)) = task_disables.recv() => {
                match dispatch_list_flow_triggers(&bus, ListFlowTriggersInput { flow_id }).await {
                    Ok(output) => {
                        if let Some(mut trigger) = output.triggers.into_iter().find(|trigger| trigger.trigger_id.to_string() == trigger_id) {
                            trigger.enabled = false;
                            if let Err(error) = dispatch_update_flow_trigger(&bus, UpdateFlowTriggerInput { trigger }).await {
                                tracing::warn!(%error, "task trigger disable failed");
                            }
                        } else {
                            tracing::warn!(%flow_id, "task trigger not found for disable");
                        }
                    }
                    Err(error) => tracing::warn!(%error, "task trigger lookup failed"),
                }
            }
            _ = retry.tick() => {
                let started = Instant::now();
                if let Err(error) = super::preserved::sweep::sweep(&config_dir, hook.settings()).await {
                    tracing::warn!(%error, "preserved source recovery deferred");
                }
                if let Err(error) = hook.reconcile_change_registrations().await {
                    tracing::warn!(%error, "change registration recovery deferred");
                }
                if let Err(error) = hook.reconcile_received_registrations().await {
                    tracing::warn!(%error, "received review recovery deferred");
                }
                if let Some(worker) = &removal {
                    if let Err(error) = crate::project::removal::recover(
                        &config_dir,
                        &bus,
                        &worker.enclave,
                        &worker.machine_signing,
                        worker.peer.as_ref(),
                    ).await {
                        tracing::warn!(%error, cause = ?error, "machine removal recovery deferred");
                    }
                    if let Err(error) = crate::project::rotation_delivery::retry_pending(
                        &config_dir,
                        &bus,
                        &worker.machine_signing,
                        worker.peer.as_ref(),
                    ).await {
                        tracing::warn!(%error, "certificate rotation delivery deferred");
                    }
                    if let Some(peer) = &worker.peer
                        && let Err(error) = crate::project::routine_handoff::retry_pending(&config_dir, &bus, peer).await
                    {
                        tracing::warn!(%error, "task handoff recovery deferred");
                    }
                }
                match terminal_pending(&config_dir).await {
                    Ok(ids) => for id in ids {
                        if let Some(sender) = sender.upgrade() {
                            let _ = sender.send(LandingWork::Publication(id));
                        }
                    },
                    Err(error) => tracing::warn!(%error, "delegated result recovery deferred"),
                }
                tracing::debug!(elapsed_ms = started.elapsed().as_millis(), "Project landing recovery checks finished");
            }
            _ = maintenance.tick() => {
                if let Err(error) = super::preserved::sweep::sweep(&config_dir, hook.settings()).await {
                    tracing::warn!(%error, "preserved source maintenance deferred");
                }
                if let Err(error) = hook.reconcile_change_registrations().await {
                    tracing::warn!(%error, "change registration maintenance reconciliation deferred");
                }
                if let Err(error) = hook.reconcile_received_registrations().await {
                    tracing::warn!(%error, "received review maintenance reconciliation deferred");
                }
                if let Err(error) = hook.reconcile_execution_effects().await {
                    tracing::warn!(%error, "execution-chain maintenance reconciliation deferred");
                }
                if let Err(error) = super::sweep_expired_records(&config_dir, &bus).await {
                    tracing::warn!(%error, "discarded record maintenance deferred");
                }
                sweep_recipient_coverage(&config_dir, &bus).await;
                hook.release_landed_executions().await;
            }
            request = requests.recv() => {
                let Some(request) = request else { break };
                let request = match request {
                    LandingWork::ReconcileChanges => {
                        if let Err(error) = hook.reconcile_change_registrations().await {
                            tracing::warn!(%error, "change registration reconciliation deferred");
                        }
                        if let Err(error) = hook.reconcile_received_registrations().await {
                            tracing::warn!(%error, "received review reconciliation deferred");
                        }
                        continue;
                    }
                    LandingWork::Landing(request) => request,
                    LandingWork::Release { flow_id, execution_id, queued_at, reply } => {
                        let started = Instant::now();
                        tracing::debug!(%flow_id, %execution_id, queue_ms = queued_at.elapsed().as_millis(), "Landing worker started workspace release");
                        let result = hook.release_landed_for_ticket(flow_id, execution_id).await;
                        tracing::debug!(%flow_id, %execution_id, elapsed_ms = started.elapsed().as_millis(), status = ?result.as_ref().ok(), "Landing worker finished workspace release");
                        let _ = reply.send(result);
                        continue;
                    }
                    LandingWork::Capture(item) => {
                        let ticket_id = item.identity.ticket_id.clone();
                        match process_capture(&config_dir, hook.settings(), item).await {
                            Ok(CaptureOutcome::Captured(_)) => hook.notify_ticket_evidence(&ticket_id).await,
                            Ok(CaptureOutcome::NoCapture) => {}
                            Err(error) => tracing::debug!(%error, "task capture skipped"),
                        }
                        continue;
                    }
                    LandingWork::Publication(id) => {
                        if let Err(error) = publish_terminal_result(&config_dir, &bus, id).await {
                            tracing::warn!(%id, %error, "delegated result publication deferred");
                        }
                        continue;
                    }
                };
                let execution_id = request.execution_id;
                let started = Instant::now();
                tracing::debug!(%execution_id, "Landing worker started landing");
                let result = hook.decide_landing(&bus, execution_id, request.decision, request.commit_message).await;
                let landed = result.is_ok();
                tracing::debug!(%execution_id, elapsed_ms = started.elapsed().as_millis(), landed, "Landing ceremony returned");
                // Release before replying, so a landed workspace is gone once its landing is acknowledged.
                if landed {
                    let started = Instant::now();
                    tracing::debug!(%execution_id, "Starting release sweep before acknowledging landing");
                    hook.release_landed_executions().await;
                    tracing::debug!(%execution_id, elapsed_ms = started.elapsed().as_millis(), "Finished release sweep before acknowledging landing");
                }
                let _ = request.reply.send(result);
                if landed {
                    sweep_recipient_coverage(&config_dir, &bus).await;
                }
            }
        }
    }
}

async fn sweep_recipient_coverage(config_dir: &Path, bus: &BusRpcContext) {
    let controllers = match authorized_controllers(config_dir).await {
        Ok(controllers) => controllers,
        Err(error) => {
            tracing::warn!(%error, "record recipient discovery deferred");
            return;
        }
    };
    for controller in controllers {
        match super::recipient::ensure_coverage(config_dir, bus, &controller).await {
            Ok(progress) if progress.pending > 0 => {
                tracing::warn!(
                    pending = progress.pending,
                    issued = progress.issued,
                    "record recipient coverage pending"
                );
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "record recipient coverage deferred"),
        }
    }
}
