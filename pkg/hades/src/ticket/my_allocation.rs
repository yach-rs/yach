//! Read-only allocation for an authenticated caller, gated by trusted scope evidence.

use std::collections::BTreeMap;

use aves::auth::AuthProjection;
use aves::runtime::ServiceReader;
use chrono::{DateTime, TimeDelta, Utc};
use corv::{
    DiscussAllowanceProjection, DiscussError, DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use crate::utils::allowance::{Pace, parse_time, response_windows, unavailable};
use crate::utils::error::YachError;

use super::actor::{Actor, OperationCompletion};
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::types::{TicketError, TicketShapeError};

/// Caller-scoped allocation, or why it cannot be disclosed.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MyAllocation {
    Available(Box<AllocationReading>),
    Unavailable { reason: AllocationUnavailable },
}

/// Reasons a caller's allocation cannot be returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AllocationUnavailable {
    NoObservation,
    NoApplicableWindow,
    ScopeNotVerified,
}

/// Measurements from one verified provider credential scope.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AllocationReading {
    pub provider: String,
    pub observed_at: Option<String>,
    pub age_seconds: Option<i64>,
    pub stale: bool,
    pub windows: Vec<AllocationWindow>,
}

/// A partially or fully measured provider window.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AllocationWindow {
    pub name: String,
    pub kind: Option<String>,
    pub window_minutes: Option<i64>,
    pub used_percent: Option<f64>,
    pub even_pace_percent: Option<f64>,
    pub resets_at: Option<String>,
}

/// Identity resolved from the authenticated caller.
#[derive(Clone, Debug)]
pub struct AllocationCaller {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Retained for a future trusted session-scope evidence source")
    )]
    pub(super) session_id: DiscussSessionId,
    pub(super) provider: String,
}

/// Evidence that an exact provider and account are the caller's credential scope.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Bound is the seam for a future trusted scope source")
)]
pub(super) enum ScopeEvidence {
    Unavailable,
    Bound(BoundScope),
}

pub(super) struct BoundScope {
    pub(super) provider: String,
    pub(super) account: Option<String>,
}

/// No trusted scope source exists in the pinned graph; activating one is a sibling-repository contract decision.
pub(super) fn production_evidence(_caller: &AllocationCaller) -> ScopeEvidence {
    ScopeEvidence::Unavailable
}

/// Resolve the verified identity without rejecting flow-node sessions.
pub(super) async fn attribute(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
) -> Result<AllocationCaller, TicketError> {
    let service = identity.get().ok_or(TicketError::CallerUnverified)?;
    let resolved = service
        .resolve_session_identity(ResolveSessionIdentityInput {
            issuer: projection.issuer,
            subject: projection.sub,
            allow_provider_label: false,
        })
        .await
        .map_err(|_| TicketError::CallerUnverified)?;
    if resolved.agent_provider.trim().is_empty() {
        return Err(TicketError::CallerUnverified);
    }
    Ok(AllocationCaller {
        session_id: resolved.discuss_session_id,
        provider: resolved.agent_provider,
    })
}

/// The absence of accounting is ordinary; preserve every other failure.
pub(super) fn entries_or_empty(
    result: Result<Vec<DiscussAllowanceProjection>, YachError>,
) -> Result<Vec<DiscussAllowanceProjection>, TicketError> {
    match result {
        Ok(entries) => Ok(entries),
        Err(YachError::Discuss(DiscussError::AccountingUnavailable)) => Ok(Vec::new()),
        Err(YachError::Discuss(error)) => Err(TicketError::Shape(Box::new(TicketShapeError::Discuss(error)))),
        Err(error) => Err(TicketError::archive_source(error)),
    }
}

/// Select only a recent observation whose credential scope is independently bound.
pub(super) fn allocation_from_snapshot(
    caller: &AllocationCaller,
    entries: &[DiscussAllowanceProjection],
    evidence: &ScopeEvidence,
    now: DateTime<Utc>,
) -> MyAllocation {
    let mut readings = BTreeMap::new();
    for entry in entries
        .iter()
        .filter(|entry| entry.provider == caller.provider && !unavailable(entry))
    {
        let Some(at) = entry
            .fetched_at
            .as_deref()
            .and_then(parse_time)
            .map(|at| at.to_utc())
        else {
            continue;
        };
        if at < now - TimeDelta::hours(24) {
            continue;
        }
        let reading = readings
            .entry(entry.account.as_deref())
            .or_insert((entry, at));
        if at > reading.1 {
            *reading = (entry, at);
        }
    }
    if readings.is_empty() {
        return MyAllocation::Unavailable {
            reason: AllocationUnavailable::NoObservation,
        };
    }
    let ScopeEvidence::Bound(bound) = evidence else {
        return MyAllocation::Unavailable {
            reason: AllocationUnavailable::ScopeNotVerified,
        };
    };
    if bound.provider != caller.provider || readings.len() != 1 || !readings.contains_key(&bound.account.as_deref()) {
        return MyAllocation::Unavailable {
            reason: AllocationUnavailable::ScopeNotVerified,
        };
    }
    let (entry, at) = readings.into_values().next().expect("one verified reading");
    let windows: Vec<_> = response_windows(entry)
        .into_iter()
        .map(|item| AllocationWindow {
            name: item.machine_name(),
            kind: item.kind.map(str::to_owned),
            window_minutes: item.window.window_minutes,
            used_percent: item
                .window
                .used_percent
                .is_finite()
                .then_some(item.window.used_percent),
            even_pace_percent: Pace::new(item.window, now.timestamp_millis()).map(|pace| pace.even_pace_percent()),
            resets_at: item
                .window
                .resets_at
                .clone()
                .filter(|value| parse_time(value).is_some()),
        })
        .collect();
    if windows.is_empty() {
        return MyAllocation::Unavailable {
            reason: AllocationUnavailable::NoApplicableWindow,
        };
    }
    MyAllocation::Available(Box::new(AllocationReading {
        provider: caller.provider.clone(),
        observed_at: entry.fetched_at.clone(),
        age_seconds: Some((now - at).num_seconds().max(0)),
        stale: entry.stale.is_some(),
        windows,
    }))
}

#[derive(Deserialize)]
struct CurrentAllowance {
    entries: Vec<DiscussAllowanceProjection>,
}

impl Actor {
    pub(super) fn start_my_allocation(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::AttributedMyAllocation { caller } = request.payload else {
            unreachable!()
        };
        let services = self.interactive_services();
        operations.spawn(async move {
            let result = async {
                let descriptor = corv::discuss_operation_descriptors_with_root_error::<YachError>()
                    .into_iter()
                    .find(|descriptor| descriptor.qualified_operation == "discuss.getCurrentAllowance")
                    .ok_or_else(|| {
                        YachError::Discuss(DiscussError::UnsupportedCapability {
                            capability: "discuss.getCurrentAllowance".to_owned(),
                        })
                    })?;
                let output = (descriptor.dispatch)(services.bus_context, serde_json::json!({})).await?;
                let reply: CurrentAllowance = serde_json::from_value(output).map_err(DiscussError::from)?;
                Ok::<_, YachError>(reply.entries)
            }
            .await;
            let result = entries_or_empty(result).map(|entries| {
                let evidence = production_evidence(&caller);
                TicketResponse::MyAllocationFound {
                    allocation: allocation_from_snapshot(&caller, &entries, &evidence, Utc::now()),
                }
            });
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }
}
