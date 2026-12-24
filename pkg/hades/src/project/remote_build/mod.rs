//! Remote build admission, transfer and journal contracts.

mod admission;
mod capture;
mod executor;
mod journal;
mod owner;
mod receiver;
mod recovery;

pub use admission::BuildTargetMachine;
pub(in crate::project) use admission::authorized_machines;
pub use admission::{
    AdmissionHandoff, AdmissionRecord, AdmissionState, BuildRequester, Confirmation, RemoteDelegation,
};
pub use journal::{CancelAnswer, RemoteBuildState, RemoteOutcome, RemoteReportNotice, RemoteRole};
pub(super) use owner::OwnerCommand;
