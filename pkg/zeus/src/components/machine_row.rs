//! Shared native machine rows for project Terrain, ticket Terrain and the project flyover.

use aves::auth::MachineIssuerId;
use aves::machine::MachineStatus;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use gpui::{App, Div, ParentElement as _, div};

use crate::application::shell::services::DomainServices;
use crate::components::marks::MarkState;
use crate::components::rail::{RailRow, rail_empty};
use crate::labels::project_view as labels;
use aves::coordination::{DomainId, PublicKey, SignedBody, UserId};
use hades::coordination::MachineBound;
use hades::enclave::{
    ReadCertificateAnchorInput, ReadCertifiedMachinesInput, ReadRootStateInput, ReadSonyaPublicKeyInput, RootMechanism,
    RootStatus,
};
use hades::project::delegation::DelegationPhase;
use hades::ticket::{TicketDetail, TicketStageDetail};
use hermes::GlobalUnit;

/// Public certification facts for machine placement.
#[derive(Default)]
pub(crate) struct CertificationFacts {
    bindings: Option<Vec<String>>,
}

/// Certification facts as the store holds them; each part is read only after an enclave or profile change.
pub(crate) async fn read_certification(domains: &DomainServices) -> CertificationFacts {
    let user = domains
        .store
        .user_state()
        .and_then(Result::ok)
        .and_then(|state| state.public_id);
    let bindings = match user {
        Some(expected_user) => stored_certified_machines(domains, expected_user)
            .await
            .ok()
            .map(|bindings| {
                bindings
                    .iter()
                    .map(|signed| labels::key_hex(&signed.body.machine_key.0))
                    .collect()
            }),
        None => None,
    };
    CertificationFacts { bindings }
}

/// This machine's status, held by the store until a Machine broadcast.
pub(crate) async fn stored_machine_status(domains: &DomainServices) -> Result<MachineStatus, ()> {
    domains
        .store
        .query_global(GlobalUnit::Machine, "status", |requests| async move {
            dispatch_read_machine_status(&requests, ReadMachineStatusInput {}).await
        })
        .await
        .map(|output| output.status.clone())
        .map_err(|_| ())
}

/// Root custody and its unlock mechanisms, held by the store until an enclave broadcast.
pub(crate) async fn stored_root_state(domains: &DomainServices) -> Result<(RootStatus, Vec<RootMechanism>), ()> {
    let enclave = domains.enclave.clone();
    domains
        .store
        .query_global(GlobalUnit::Enclave, "root", |_| async move {
            enclave
                .ok_or(())?
                .read_root_state(ReadRootStateInput {})
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| (output.status, output.mechanisms.clone()))
}

/// The user's certified machines, held by the store until an enclave or profile change.
pub(crate) async fn stored_certified_machines(
    domains: &DomainServices,
    expected_user: UserId,
) -> Result<Vec<SignedBody<MachineBound>>, ()> {
    let enclave = domains.enclave.clone();
    let key = ["certified:", &labels::key_hex(&expected_user.0)].concat();
    domains
        .store
        .query_global(GlobalUnit::Enclave, &key, |_| async move {
            enclave
                .ok_or(())?
                .read_certified_machines(ReadCertifiedMachinesInput { expected_user })
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| output.bindings.clone())
}

/// This machine's Sonya public key, held by the store until an enclave broadcast.
pub(crate) async fn stored_sonya_key(domains: &DomainServices) -> Result<[u8; 32], ()> {
    let enclave = domains.enclave.clone();
    domains
        .store
        .query_global(GlobalUnit::Enclave, "sonya-key", |_| async move {
            enclave
                .ok_or(())?
                .read_sonya_public_key(ReadSonyaPublicKeyInput {})
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| output.public_key.0)
}

/// The certificate trust anchor, held by the store until an enclave broadcast.
pub(crate) async fn stored_anchor(domains: &DomainServices) -> Result<(PublicKey, DomainId), ()> {
    let enclave = domains.enclave.clone();
    domains
        .store
        .query_global(GlobalUnit::Enclave, "anchor", |_| async move {
            enclave
                .ok_or(())?
                .read_certificate_anchor(ReadCertificateAnchorInput {})
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| (output.public_key, output.domain))
}

fn certification_line(facts: &CertificationFacts, key: &str) -> &'static str {
    match &facts.bindings {
        Some(bindings) if bindings.iter().any(|machine| machine == key) => labels::CERTIFIED,
        Some(_) => labels::NOT_CERTIFIED,
        None => labels::CERTIFICATION_UNAVAILABLE,
    }
}

/// Independent reads continue to work when a project has no local checkout.
pub(crate) async fn read_machine_facts(domains: &DomainServices) -> (Option<MachineStatus>, Option<RootStatus>) {
    let machine = stored_machine_status(domains).await.ok();
    let root = stored_root_state(domains)
        .await
        .ok()
        .map(|(status, _)| status);
    (machine, root)
}

fn delegation_line(phase: Option<DelegationPhase>) -> &'static str {
    match phase {
        Some(DelegationPhase::Prepared) => labels::DELEGATION_PREPARED,
        Some(DelegationPhase::StartAttempted) => labels::DELEGATION_START_ATTEMPTED,
        Some(DelegationPhase::Failed) => labels::DELEGATION_FAILED,
        Some(DelegationPhase::Running) => labels::DELEGATION_RUNNING,
        Some(DelegationPhase::Finished) => labels::DELEGATION_FINISHED,
        Some(DelegationPhase::Landed) => labels::DELEGATION_LANDED,
        None => labels::DELEGATION_UNKNOWN,
    }
}

/// Where one stage runs, as one rail row: the machine, its certification and any remote run, under a hollow mark
/// since placement is a fact, not a state. The caller heads the section.
pub(crate) fn stage_placement(
    status: Option<&MachineStatus>,
    facts: &CertificationFacts,
    detail: &TicketDetail,
    stage_number: u32,
    cx: &App,
) -> Div {
    let Some(stage) = detail.stages.as_ref().and_then(|stages| {
        stages
            .iter()
            .find(|stage| stage.stage_number == stage_number)
    }) else {
        return rail_empty(labels::STAGES_UNAVAILABLE, cx);
    };
    let (runs_on, meta) = placement_lines(status, facts, stage, labels::runs_on_here, labels::runs_on);
    div().child(
        RailRow::new(("stage-placement", stage_number as usize), runs_on)
            .mark(MarkState::Unavailable)
            .meta(meta)
            .render(cx),
    )
}

/// Resolve the same placement and certification for compact records and rail rows.
pub(crate) fn placement_lines(
    status: Option<&MachineStatus>,
    facts: &CertificationFacts,
    stage: &TicketStageDetail,
    here: impl FnOnce(&str) -> String,
    remote: impl FnOnce(&str) -> String,
) -> (String, String) {
    let local = status.map(|status| &status.inventory.local);
    let local_id = local
        .and_then(|local| local.machine_key.parse::<MachineIssuerId>().ok())
        .map(|id| id.to_string());
    let (runs_on, key) = match (&stage.placement_machine, local) {
        (None, Some(local)) => (here(&local.name), Some(local.machine_key.clone())),
        (Some(target), Some(local)) if local_id.as_deref() == Some(target.to_string().as_str()) => {
            (here(&local.name), Some(local.machine_key.clone()))
        }
        (None, None) => (labels::RUNS_ON_LOCAL_DEFAULT.to_owned(), None),
        (Some(target), _) => {
            let key = status.and_then(|status| {
                status
                    .peers
                    .admitted_remote_machines
                    .iter()
                    .find(|key| {
                        key.parse::<MachineIssuerId>()
                            .is_ok_and(|id| id.to_string() == target.to_string())
                    })
                    .cloned()
            });
            (remote(&target.to_string()), key)
        }
    };
    let certification = key.map_or(labels::CERTIFICATION_UNAVAILABLE, |key| certification_line(facts, &key));
    let meta = std::iter::once(certification)
        .chain(
            stage
                .delegation_id
                .map(|_| delegation_line(stage.delegation_phase)),
        )
        .collect::<Vec<_>>()
        .join(crate::labels::reviews::META_SEPARATOR);
    (runs_on, meta)
}
