//! Verify the first-touch handoff and manage its durable automatic cue.

use aves::bus::BusRpcContext;
use corv::{DiscussChatTurnRecord, DiscussSessionId, DiscussTranscriptPage, LoadSessionInput, SessionLoadOutput};
use hades::project::{PrepareHelloWorldInput, dispatch_prepare_hello_world};
use hades::ticket::TicketId;
use hades::user::{
    FailHelloWorldCueInput, HelloWorldCueState, ReadHelloWorldCueInput, RecordHelloWorldCueInput,
    ResolveHelloWorldCueInput, UserSudoService,
};
use hades::utils::ticket_link::YachLink;
use markdown::{ParseOptions, mdast::Node, to_mdast};
use serde_json::Value;
use std::future::Future;

use super::navigation::{WorkshopDeliveryError, deliver_workshop_message};
use super::services::DomainServices;
use crate::chat::EmbeddedChatInputs;

const INTRO: &str = include_str!("../../../../content/onboarding/handoff-intro.md");
const CUE: &str = include_str!("../../../../content/onboarding/handoff-cue.md");
const SONYA: &str = "chief-of-staff";

async fn latest(bus: &BusRpcContext, session: DiscussSessionId) -> Result<SessionLoadOutput, corv::DiscussError> {
    corv::dispatch_load_session(
        bus,
        LoadSessionInput {
            discuss_session_id: session,
            page: Some(DiscussTranscriptPage {
                part_limit: 100,
                before: None,
            }),
        },
    )
    .await
}

fn text(value: &Value) -> String {
    if let Some(parts) = value.get("parts").and_then(Value::as_array) {
        return parts
            .iter()
            .filter_map(|part| match part.get("kind")?.as_str()? {
                "text" => part.get("text")?.as_str(),
                "content" => {
                    let block = part.get("block")?;
                    (block.get("type")?.as_str()? == "text")
                        .then(|| block.get("text")?.as_str())
                        .flatten()
                }
                _ => None,
            })
            .collect();
    }
    value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn has_link(node: &Node, source: &str, intro: &str, ticket: &TicketId) -> bool {
    if let Node::Link(link) = node
        && link
            .position
            .as_ref()
            .and_then(|position| source.get(..position.start.offset))
            .is_some_and(|prefix| {
                prefix
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .contains(intro)
            })
        && link.url.parse::<YachLink>() == Ok(YachLink::TicketConversation(ticket.clone()))
    {
        return true;
    }
    node.children().is_some_and(|children| {
        children
            .iter()
            .any(|child| has_link(child, source, intro, ticket))
    })
}

fn sonya_author(content: &Value) -> bool {
    match content.get("author") {
        None | Some(Value::Null) => true,
        Some(Value::String(author)) => author == SONYA,
        Some(_) => false,
    }
}

fn matches_turn(role: &str, content: &Value, ticket: &TicketId) -> bool {
    if role != "assistant" || !sonya_author(content) {
        return false;
    }
    let source = text(content);
    let intro = INTRO.split_whitespace().collect::<Vec<_>>().join(" ");
    to_mdast(&source, &ParseOptions::gfm())
        .ok()
        .is_some_and(|root| has_link(&root, &source, &intro, ticket))
}

fn page_has_handoff(page: &SessionLoadOutput, ticket: &TicketId) -> bool {
    page.turns.iter().any(|turn| {
        serde_json::from_str::<Value>(&turn.content_json)
            .ok()
            .is_some_and(|content| matches_turn(&turn.role, &content, ticket))
    })
}

/// A failed or incomplete read cannot establish that the handoff exists.
pub(crate) async fn handoff_present(
    bus: &BusRpcContext,
    app_session: DiscussSessionId,
    hello_world: &TicketId,
) -> bool {
    latest(bus, app_session)
        .await
        .is_ok_and(|page| page_has_handoff(&page, hello_world))
}

/// The outcome of a preparation and cue attempt.
pub(crate) enum HandoffRetry {
    Present,
    Pending,
    Failed,
}

/// Prepare the ticket, then send at most one unresolved automatic cue.
pub(crate) async fn retry_handoff(
    domains: &DomainServices,
    inputs: &EmbeddedChatInputs,
    app_session: DiscussSessionId,
    hello_world: &TicketId,
) -> HandoffRetry {
    let Ok(prepared) = dispatch_prepare_hello_world(&domains.requests, PrepareHelloWorldInput {}).await else {
        return HandoffRetry::Failed;
    };
    if &prepared.ticket_id != hello_world {
        return HandoffRetry::Failed;
    }
    let Ok(page) = latest(&domains.requests, app_session).await else {
        return HandoffRetry::Failed;
    };
    let Ok(state) = domains
        .user
        .read_hello_world_cue(ReadHelloWorldCueInput {})
        .await
    else {
        return HandoffRetry::Failed;
    };
    if page_has_handoff(&page, hello_world) {
        if state.cue == HelloWorldCueState::Pending
            && domains
                .user
                .resolve_hello_world_cue(ResolveHelloWorldCueInput {})
                .await
                .is_err()
        {
            return HandoffRetry::Failed;
        }
        return HandoffRetry::Present;
    }
    attempt_cue(
        state.cue,
        || async {
            domains
                .user
                .record_hello_world_cue(RecordHelloWorldCueInput {})
                .await
                .map(|_| ())
        },
        || deliver_workshop_message(domains, inputs, app_session, Some(CUE.to_owned())),
        || async {
            domains
                .user
                .fail_hello_world_cue(FailHelloWorldCueInput {})
                .await
                .map(|_| ())
        },
    )
    .await
}

async fn attempt_cue<T, E, R, RF, D, DF, F, FF>(
    state: HelloWorldCueState,
    reserve: R,
    deliver: D,
    fail: F,
) -> HandoffRetry
where
    R: FnOnce() -> RF,
    RF: Future<Output = Result<(), E>>,
    D: FnOnce() -> DF,
    DF: Future<Output = Result<T, WorkshopDeliveryError>>,
    F: FnOnce() -> FF,
    FF: Future<Output = Result<(), E>>,
{
    if !matches!(state, HelloWorldCueState::None | HelloWorldCueState::SettledFailure) {
        return HandoffRetry::Pending;
    }
    if reserve().await.is_err() {
        return HandoffRetry::Failed;
    }
    finish_cue_delivery(deliver().await, fail).await
}

async fn finish_cue_delivery<T, E, F, FF>(result: Result<T, WorkshopDeliveryError>, fail: F) -> HandoffRetry
where
    F: FnOnce() -> FF,
    FF: Future<Output = Result<(), E>>,
{
    match result {
        Ok(_) => HandoffRetry::Pending,
        Err(WorkshopDeliveryError::Unsent(_)) => {
            // If settlement fails, the reservation remains pending and prevents a duplicate.
            let _ = fail().await;
            HandoffRetry::Failed
        }
        Err(WorkshopDeliveryError::Unknown(_)) => HandoffRetry::Failed,
    }
}

fn cue_answered(turns: &[DiscussChatTurnRecord]) -> bool {
    let cue = turns
        .iter()
        .filter(|turn| turn.role == "user")
        .filter(|turn| {
            serde_json::from_str::<Value>(&turn.content_json)
                .ok()
                .is_some_and(|content| text(&content).trim() == CUE.trim())
        })
        .map(|turn| turn.position)
        .max();
    cue.is_some_and(|position| {
        turns.iter().any(|turn| {
            turn.position > position
                && turn.role == "assistant"
                && serde_json::from_str::<Value>(&turn.content_json)
                    .ok()
                    .is_some_and(|content| sonya_author(&content))
        })
    })
}

/// Settle only after a persisted answer to the cue and an idle session are observed.
pub(crate) async fn settle_cue(
    bus: &BusRpcContext,
    user: &dyn UserSudoService,
    app_session: DiscussSessionId,
    hello_world: &TicketId,
) {
    let Ok(state) = user.read_hello_world_cue(ReadHelloWorldCueInput {}).await else {
        return;
    };
    if state.cue != HelloWorldCueState::Pending {
        return;
    }
    let Ok(page) = latest(bus, app_session).await else {
        return;
    };
    if page_has_handoff(&page, hello_world) {
        let _ = user
            .resolve_hello_world_cue(ResolveHelloWorldCueInput {})
            .await;
    } else if !page.session.active_turn && cue_answered(&page.turns) {
        let _ = user.fail_hello_world_cue(FailHelloWorldCueInput {}).await;
    }
}

#[cfg(test)]
mod tests {
    use super::WorkshopDeliveryError;
    use super::{HandoffRetry, INTRO, attempt_cue, matches_turn};
    use hades::ticket::TicketId;
    use hades::user::HelloWorldCueState;
    use serde_json::json;
    use std::cell::Cell;

    #[tokio::test]
    async fn cue_retries_after_unsent_but_not_unknown() {
        for (failure, unknown) in [("load", false), ("reconnect", false), ("send", true)] {
            let state = Cell::new(HelloWorldCueState::None);
            let sends = Cell::new(0);
            let first = attempt_cue(
                state.get(),
                || async {
                    state.set(HelloWorldCueState::Pending);
                    Ok::<_, ()>(())
                },
                || async {
                    assert_eq!(state.get(), HelloWorldCueState::Pending);
                    if unknown {
                        sends.set(sends.get() + 1);
                        Err::<(), _>(WorkshopDeliveryError::Unknown(failure.to_owned()))
                    } else {
                        Err(WorkshopDeliveryError::Unsent(failure.to_owned()))
                    }
                },
                || async {
                    state.set(HelloWorldCueState::SettledFailure);
                    Ok::<_, ()>(())
                },
            )
            .await;
            assert!(matches!(first, HandoffRetry::Failed));
            assert_eq!(
                state.get(),
                if unknown {
                    HelloWorldCueState::Pending
                } else {
                    HelloWorldCueState::SettledFailure
                }
            );
            let retry = attempt_cue(
                state.get(),
                || async {
                    state.set(HelloWorldCueState::Pending);
                    Ok::<_, ()>(())
                },
                || async {
                    sends.set(sends.get() + 1);
                    Ok::<_, WorkshopDeliveryError>(())
                },
                || async {
                    state.set(HelloWorldCueState::SettledFailure);
                    Ok::<_, ()>(())
                },
            )
            .await;
            assert!(matches!(retry, HandoffRetry::Pending));
            assert_eq!(sends.get(), 1);
            assert_eq!(state.get(), HelloWorldCueState::Pending);
        }
    }

    #[test]
    fn handoff_requires_ordered_intro_and_sonya_attribution() {
        let ticket = TicketId("hello".into());
        let link = "[Open in Chat](yach://ticket/hello/chat)";
        for (role, author, message, expected) in [
            ("assistant", "chief-of-staff", ["A paraphrase ", link].concat(), false),
            ("assistant", "chief-of-staff", link.to_owned(), false),
            ("assistant", "chief-of-staff", [link, " ", INTRO].concat(), false),
            ("assistant", "other", [INTRO, " ", link].concat(), false),
            ("user", "chief-of-staff", [INTRO, " ", link].concat(), false),
            ("assistant", "chief-of-staff", [INTRO, " ", link].concat(), true),
        ] {
            assert_eq!(
                matches_turn(role, &json!({"author": author, "text": message}), &ticket),
                expected
            );
        }
        let text = [INTRO, " ", link].concat();
        assert!(matches_turn("assistant", &json!({"text": text}), &ticket));
        assert!(matches_turn(
            "assistant",
            &json!({"author": null, "text": text}),
            &ticket
        ));
    }
}
