use aves::flow::{FlowExecutionSnapshot, FlowExecutionStatus, FlowId};

use crate::gate::{
    DebateBindingLookup, DebateBindingState, DebateBindingView, DebateBindingWrite, DebateBlockReason, GateError,
    GateSudoService, ReadDebateBindingInput, RecordDebateBindingInput, VerifyDebateInput,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Verify,
    Block,
    Wait,
}

pub(super) fn action(state: DebateBindingState, evidence_stored: bool, status: &FlowExecutionStatus) -> Action {
    if !matches!(
        status,
        FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
    ) {
        Action::Wait
    } else if evidence_stored {
        Action::Verify
    } else if matches!(state, DebateBindingState::Started | DebateBindingState::Bound)
        && matches!(status, FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted)
    {
        Action::Block
    } else {
        Action::Wait
    }
}

#[async_trait::async_trait]
pub(super) trait DebateGate: Send + Sync {
    async fn binding(&self, flow_id: FlowId) -> Result<Option<DebateBindingView>, GateError>;
    async fn verify(&self, binding: &DebateBindingView) -> Result<(), GateError>;
    async fn block(&self, binding: &DebateBindingView) -> Result<(), GateError>;
}

#[async_trait::async_trait]
impl DebateGate for dyn GateSudoService + '_ {
    async fn binding(&self, flow_id: FlowId) -> Result<Option<DebateBindingView>, GateError> {
        Ok(self
            .read_debate_binding(ReadDebateBindingInput {
                by: DebateBindingLookup::Flow { flow_id },
            })
            .await?
            .binding)
    }

    async fn verify(&self, binding: &DebateBindingView) -> Result<(), GateError> {
        self.verify_debate(VerifyDebateInput {
            ticket_id: binding.ticket_id.clone(),
            stage_number: binding.stage_number,
            execution_id: binding.execution_id,
        })
        .await?;
        Ok(())
    }

    async fn block(&self, binding: &DebateBindingView) -> Result<(), GateError> {
        self.record_debate_binding(RecordDebateBindingInput {
            ticket_id: binding.ticket_id.clone(),
            stage_number: binding.stage_number,
            execution_id: binding.execution_id,
            write: DebateBindingWrite::Blocked {
                reason: DebateBlockReason::FlowFailedWithoutEvidence,
            },
        })
        .await?;
        Ok(())
    }
}

/// Route a debate terminal using only the Gate-owned correlation and evidence.
pub(super) async fn handle(gate: &dyn GateSudoService, snapshot: &FlowExecutionSnapshot) -> Result<bool, GateError> {
    route(gate, snapshot).await
}

pub(super) async fn route<G: DebateGate + ?Sized>(
    gate: &G,
    snapshot: &FlowExecutionSnapshot,
) -> Result<bool, GateError> {
    let Some(binding) = gate.binding(snapshot.flow_id).await? else {
        return Ok(false);
    };
    match action(binding.state, binding.evidence_stored, &snapshot.status) {
        Action::Verify => gate.verify(&binding).await?,
        Action::Block => gate.block(&binding).await?,
        Action::Wait => {}
    }
    Ok(true)
}
