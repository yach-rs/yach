//! Durable participant identities, annotated independently of message eligibility.

use corv::DiscussSessionId;
use hades::project::{ListResearcherSessionsInput, SonyaScope, SonyaScopeSession, dispatch_list_researcher_sessions};
use hades::ticket::{SequenceDefinition, StageLandingState, TicketState};
use hades::utils::session_enqueue::SessionEnqueue;

use super::{Store, StoredTicket};

/// Why a participant can or cannot be selected now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DebateAvailability {
    Ready,
    Busy,
    Disconnected,
    Concluded,
}

/// The durable owner of a conversation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DebateCandidateKind {
    Ticket { ticket_id: String },
    ProjectSonya { project_id: String },
    WorkshopSonya,
    Researcher { researcher_id: String },
}

/// A durable conversation offered for debate setup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DebateCandidate {
    pub session: DiscussSessionId,
    pub kind: DebateCandidateKind,
    pub label: String,
    pub source: String,
    pub availability: DebateAvailability,
}

fn availability(source: &dyn SessionEnqueue, session: DiscussSessionId, concluded: bool) -> DebateAvailability {
    if concluded {
        return DebateAvailability::Concluded;
    }
    let state = source.eligibility(session);
    if state.admitted && state.busy {
        DebateAvailability::Busy
    } else if !state.eligible() {
        DebateAvailability::Disconnected
    } else {
        DebateAvailability::Ready
    }
}

fn ticket_candidate(stored: &StoredTicket, source: &dyn SessionEnqueue) -> Option<DebateCandidate> {
    let view = &stored.view;
    let ticket = &view.ticket;
    if ticket.state != TicketState::Active
        || view
            .placements
            .iter()
            .any(|placement| placement.stage_number == ticket.current_stage && placement.machine.is_some())
    {
        return None;
    }
    let session = ticket.current_interactive_session()?;
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)?;
    let stage = match &entry.definition {
        SequenceDefinition::Stage { stage } => stage.name.as_deref().unwrap_or("Stage"),
        SequenceDefinition::Publication { .. } => return None,
    };
    let concluded = stored
        .detail
        .as_ref()
        .and_then(|detail| detail.stages.as_ref())
        .and_then(|stages| {
            stages
                .iter()
                .find(|facts| facts.stage_number == ticket.current_stage)
        })
        .is_some_and(|facts| matches!(&facts.landing, Some(StageLandingState::Landed { .. })));
    Some(DebateCandidate {
        session,
        kind: DebateCandidateKind::Ticket {
            ticket_id: ticket.id.0.clone(),
        },
        label: ticket.title.clone(),
        source: [ticket.title.as_str(), stage].join(" · "),
        availability: availability(source, session, concluded),
    })
}

impl Store {
    pub(super) async fn resolve_debate_candidates(
        &self,
        associations: Option<&[SonyaScopeSession]>,
        source: &dyn SessionEnqueue,
    ) -> Vec<DebateCandidate> {
        let previous = self.debate_candidates();
        let mut result = Vec::new();
        match self.tickets() {
            Some(Ok(tickets)) => result.extend(
                tickets
                    .iter()
                    .filter_map(|ticket| ticket_candidate(ticket, source)),
            ),
            _ => result.extend(
                previous
                    .iter()
                    .filter(|item| matches!(item.kind, DebateCandidateKind::Ticket { .. }))
                    .cloned(),
            ),
        }
        if let Some(associations) = associations {
            let projects = self.projects().and_then(Result::ok).unwrap_or_default();
            for association in associations {
                let (kind, description) = match &association.scope {
                    SonyaScope::Project { project_id } => (
                        DebateCandidateKind::ProjectSonya {
                            project_id: project_id.0.clone(),
                        },
                        projects
                            .iter()
                            .find(|project| project.id == project_id.0)
                            .map_or_else(|| project_id.0.clone(), |project| project.name.clone()),
                    ),
                    SonyaScope::Application => (DebateCandidateKind::WorkshopSonya, "Workshop".to_owned()),
                };
                result.push(DebateCandidate {
                    session: association.session_id,
                    kind,
                    label: "Sonya".to_owned(),
                    source: description,
                    availability: availability(source, association.session_id, false),
                });
            }
        } else {
            result.extend(
                previous
                    .iter()
                    .filter(|item| {
                        matches!(
                            item.kind,
                            DebateCandidateKind::ProjectSonya { .. } | DebateCandidateKind::WorkshopSonya
                        )
                    })
                    .cloned(),
            );
        }
        match dispatch_list_researcher_sessions(&self.inner.reads.requests, ListResearcherSessionsInput {}).await {
            Ok(output) => result.extend(
                output
                    .sessions
                    .into_iter()
                    .map(|researcher| DebateCandidate {
                        session: researcher.session_id,
                        kind: DebateCandidateKind::Researcher {
                            researcher_id: researcher.researcher_id,
                        },
                        label: researcher.name,
                        source: "Workshop researcher".to_owned(),
                        availability: availability(source, researcher.session_id, false),
                    }),
            ),
            Err(error) => {
                tracing::warn!(%error, "could not read debate researchers");
                result.extend(
                    previous
                        .into_iter()
                        .filter(|item| matches!(item.kind, DebateCandidateKind::Researcher { .. })),
                );
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use corv::DiscussSessionId;
    use hades::utils::session_enqueue::{EnqueueOutcome, SessionEligibility, SessionEnqueue};

    use super::{DebateAvailability, availability};

    struct Source(SessionEligibility);

    #[async_trait::async_trait]
    impl SessionEnqueue for Source {
        fn eligibility(&self, _: DiscussSessionId) -> SessionEligibility {
            self.0
        }

        async fn enqueue(&self, _: DiscussSessionId, _: String) -> EnqueueOutcome {
            EnqueueOutcome::Queued
        }
    }

    #[test]
    fn availability_retains_disconnected_busy_and_concluded() {
        let id = DiscussSessionId::new();
        let disconnected = Source(SessionEligibility {
            ready: false,
            admitted: false,
            busy: false,
        });
        let ready = Source(SessionEligibility {
            ready: true,
            admitted: true,
            busy: false,
        });
        let busy = Source(SessionEligibility {
            ready: true,
            admitted: true,
            busy: true,
        });
        assert_eq!(availability(&disconnected, id, false), DebateAvailability::Disconnected);
        assert_eq!(availability(&ready, id, false), DebateAvailability::Ready);
        assert_eq!(availability(&busy, id, false), DebateAvailability::Busy);
        assert_eq!(availability(&disconnected, id, true), DebateAvailability::Concluded);
    }
}
