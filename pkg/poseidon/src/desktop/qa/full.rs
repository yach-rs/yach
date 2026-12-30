//! The `full` profile: the showcase plus every other surface a capture run should find populated.

use std::collections::{HashMap, HashSet};

use aves::bus::BusRpcContext;
use aves::config::{
    ConfigError, GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section,
    dispatch_save_config_section,
};
use aves::flow::{FlowId, RuntimeConstraints};
use corv::{
    AcpProvider, AddProviderInput, DebateParticipantSelection, DebateParticipantSession, DebatePolicyCombinator,
    DebateRole, DebateRolePolicy, DebateRoleRule, DebateRoomConfig, DebateRoomId, DiscussSessionId, DiscussSettings,
    SendUserTurnInput, SetupRoomInput, dispatch_add_provider,
};
use serde_json::{Value, json};
use uuid::Uuid;

use hades::app::{YachBackend, discuss_context_operation};
use hades::project::{
    AttachProjectTaskInput, EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_attach_project_routine,
    dispatch_ensure_sonya_scope_session,
};
use hades::reviews::{
    DecideFindingAsUserInput, DecisionKind, ListReviewsInput, ReadReviewInput, dispatch_list_reviews,
    dispatch_read_review,
};
use hades::ticket::{
    CreateJustDoItInput, GetTicketInput, LaunchCurrentStageInput, ListTicketsInput, NewChatChoice, NewChatLaunch,
    dispatch_create_just_do_it, dispatch_get_ticket, dispatch_launch_current_stage, dispatch_list_tickets,
    qa_single_node,
};
use hades::user::{
    CreateResponse, CreateSavedResponseInput, CreateStickyNote, CreateStickyNoteInput, GetUserStateInput,
    MarkCelebrationShownInput, dispatch_create_saved_response, dispatch_create_sticky_note, dispatch_get_user_state,
};
use hades::utils::config::{load_chat_provider_settings, save_chat_tabs};
use hades::utils::error::{QaError, YachError};
use hades::workshop::{
    AttachWorkshopPermissionSetInput, CreateWorkshopPermissionSetInput, PermissionTarget,
    dispatch_create_workshop_permission_set,
};

use super::showcase::{
    PROVIDER, Phases, Seeding, ShowcaseTicket, TEAM, register_named_provider, run_ticket, wait_for_turn,
};

const DISCUSS_SECTION: &str = "discuss";
const PEER_PROVIDER: &str = "codex";
const PEER_TICKET_TITLE: &str = "1047: Retry Backoff Config";
const PEER_TICKET_PROMPT: &str = "Wire retry backoff to the duration parser.";
const DEBATE_QUESTION: &str = "Should negative durations return a parse error or clamp to zero?";
const DEBATE_PROMPT_MATCH: &str = "Debate question: Should negative durations";
/// The ticket whose scripted follow-up files a review with findings.
const REVIEWED: ShowcaseTicket = ShowcaseTicket {
    title: "1046: Seconds in Durations",
    prompt: "Accept seconds in duration strings.",
    follow_up: Some("Review the change before I approve it."),
    tasks: false,
    phases: Phases::Formal { approve: 0 },
};
const SONYA_PROMPT: &str = "Brief me on today.";
/// Environment names holding credentials, which are never copied into a session.
const SECRET_MARKERS: [&str; 6] = ["TOKEN", "PAT", "KEY", "SECRET", "PASSWORD", "CREDENTIAL"];
const NOTES: [&str; 3] = [
    "## Before the release\n\n- Rotate the signing key\n- Re-run the Android build\n- Check the changelog links",
    "Ask Ada whether the **archive search** needs fuzzy matching.",
    "`make zedy` takes about half an hour. Start it before lunch.",
];
const RESPONSES: [(&str, &str, &str); 3] = [
    (
        "Plan first",
        "Write the plan on the ticket before changing any file, then wait for me.",
        "Starting a ticket that touches more than one module",
    ),
    (
        "Run the gate",
        "Run the validation build and report the result. Fix what it finds before asking me.",
        "Before asking for approval",
    ),
    (
        "Smaller",
        "That is more than I asked for. Cut it to the smallest change that works.",
        "When a change grows past its ticket",
    ),
];
const AGENTS: [(&str, &str, &str, &str, &str); 2] = [
    (
        "release-captain",
        "Release Captain",
        "Release lead",
        "Plans a release and keeps its checklist honest.",
        "You lead releases. Keep the checklist current and never skip a failed check.",
    ),
    (
        "docs-editor",
        "Docs Editor",
        "Technical editor",
        "Tightens documentation without changing what it says.",
        "You edit documentation. Prefer short sentences and keep every link working.",
    ),
];

/// Seeds what the showcase leaves empty; `seeding` is the finished showcase.
pub(super) async fn seed(session: &str, seeding: &Seeding<'_>) -> Result<(), YachError> {
    let Seeding {
        requests,
        backend,
        project,
        ..
    } = seeding;
    register_default_providers(requests).await?;
    register_named_provider(session, &seeding.done(), requests, PEER_PROVIDER).await?;
    let reviewed = run_ticket(seeding, &REVIEWED).await?;
    decide_findings(requests, backend, reviewed.clone()).await?;
    let peer = seed_peer_harness_ticket(seeding).await?;
    let debate_room = seed_debate_room(seeding).await?;
    pin_chat_tabs(requests, &reviewed, &peer, debate_room).await?;
    for markdown in NOTES {
        dispatch_create_sticky_note(
            requests,
            CreateStickyNoteInput {
                note: CreateStickyNote {
                    markdown: markdown.to_owned(),
                },
            },
        )
        .await?;
    }
    for (name, message, description) in RESPONSES {
        dispatch_create_saved_response(
            requests,
            CreateSavedResponseInput {
                response: CreateResponse {
                    name: name.to_owned(),
                    message: message.to_owned(),
                    description: Some(description.to_owned()),
                    source_session: None,
                },
            },
        )
        .await?;
    }
    custom_content(requests).await?;
    permission_sets(requests, backend).await?;
    let mut routine = qa_single_node(
        FlowId(Uuid::new_v4()),
        "ShellNode",
        json!({ "commands": ["echo 'dependencies are current'"], "cwd": "." }),
        RuntimeConstraints::default(),
        false,
    );
    routine.name = "Weekly dependency check".to_owned();
    dispatch_attach_project_routine(
        requests,
        AttachProjectTaskInput {
            project_id: project.0.clone(),
            name: routine.name.clone(),
            schedule: "0 9 * * 1".to_owned(),
            event_selector: None,
            source: None,
            definition: routine,
        },
    )
    .await?;
    let sonya = dispatch_ensure_sonya_scope_session(
        requests,
        EnsureSonyaScopeSessionInput {
            scope: SonyaScope::Application,
            mode: EnsureMode::Launch,
            provider: PROVIDER.to_owned(),
            tooling: Default::default(),
        },
    )
    .await?
    .session_id;
    backend
        .discuss_streaming_service()
        .send_user_turn(SendUserTurnInput {
            discuss_session_id: sonya,
            text: SONYA_PROMPT.to_owned(),
            images: Vec::new(),
            resource_links: Vec::new(),
            audio: Vec::new(),
        })
        .await?;
    wait_for_turn(&seeding.done(), SONYA_PROMPT).await?;
    // Last, so Bills earned while seeding do not open the session on their celebrations.
    let user = backend.user_sudo_service();
    let state = dispatch_get_user_state(requests, GetUserStateInput {})
        .await?
        .state;
    for bill in state.bills.iter().filter(|bill| !bill.celebration_shown) {
        user.mark_celebration_shown(MarkCelebrationShownInput { bill: bill.number })
            .await?;
    }
    Ok(())
}

/// Registers the harnesses of the developer's own configuration beside the Showcase agent.
///
/// This copies their launch entries into the session's configuration, without credential environment values.
async fn register_default_providers(requests: &BusRpcContext) -> Result<(), YachError> {
    let Some(path) = dirs::config_dir().map(|root| root.join("yach").join("config.toml")) else {
        return Ok(());
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        tracing::warn!(path = %path.display(), "No default configuration; only the Showcase agent is registered");
        return Ok(());
    };
    let document: toml::Table = toml::from_str(&text).map_err(|error| QaError::Session(error.to_string()))?;
    let Some(mut agents) = document
        .get(DISCUSS_SECTION)
        .and_then(|section| section.get("agents"))
        .cloned()
    else {
        return Ok(());
    };
    // Credentials stay in the developer's own configuration; a session directory is not a place for them.
    for (_, agent) in agents.as_table_mut().into_iter().flatten() {
        if let Some(env) = agent.get_mut("env").and_then(toml::Value::as_array_mut) {
            env.retain(|entry| {
                let name = entry
                    .get("name")
                    .and_then(toml::Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_uppercase();
                !SECRET_MARKERS.iter().any(|marker| name.contains(marker))
            });
        }
    }
    let agents: HashMap<String, AcpProvider> = agents
        .try_into()
        .map_err(|error: toml::de::Error| QaError::Session(error.to_string()))?;
    let current = dispatch_get_config_section(
        requests,
        GetConfigSectionInput {
            section: DISCUSS_SECTION.to_owned(),
        },
    )
    .await?
    .value;
    let mut settings: DiscussSettings = serde_json::from_value(current).map_err(ConfigError::from)?;
    settings.agents.extend(agents.clone());
    dispatch_save_config_section(
        requests,
        SaveConfigSectionInput {
            section: DISCUSS_SECTION.to_owned(),
            value: json!({ "agents": serde_json::to_value(&settings.agents).map_err(ConfigError::from)? }),
        },
    )
    .await?;
    for (provider_name, provider_spec) in agents {
        let added = dispatch_add_provider(
            requests,
            AddProviderInput {
                provider_name: provider_name.clone(),
                provider_spec,
            },
        )
        .await;
        // A harness missing from this machine must not fail the whole seed.
        if let Err(error) = added {
            tracing::warn!(provider = %provider_name, %error, "Default harness was not registered");
        }
    }
    Ok(())
}

/// Decides some of the scripted review's findings as the user, leaving the rest open.
async fn decide_findings(
    requests: &BusRpcContext,
    backend: &YachBackend,
    ticket_id: hades::ticket::TicketId,
) -> Result<(), YachError> {
    let review = dispatch_list_reviews(requests, ListReviewsInput { ticket_id })
        .await?
        .reviews
        .into_iter()
        .next()
        .ok_or_else(|| QaError::Session("the Showcase agent filed no review".to_owned()))?;
    let findings = dispatch_read_review(requests, ReadReviewInput { review_id: review.id })
        .await?
        .detail
        .findings;
    let decisions = [
        (DecisionKind::Fix, None),
        (DecisionKind::Fix, None),
        (
            DecisionKind::NoFix,
            Some("Configuration is generated, never hand-written."),
        ),
    ];
    let reviews = backend.reviews_sudo_service();
    for (finding, (decision, reason)) in findings.iter().zip(decisions) {
        reviews
            .decide_finding_as_user(DecideFindingAsUserInput {
                finding_id: finding.finding.id,
                decision,
                reason: reason.map(str::to_owned),
            })
            .await?;
    }
    Ok(())
}

/// Creates custom agents, a skill and a Team for the Workshop's App libraries.
async fn custom_content(requests: &BusRpcContext) -> Result<(), YachError> {
    for (id, name, job_title, description, body) in AGENTS {
        discuss(
            requests,
            "createCustomAgent",
            json!({ "agentId": id, "name": name, "jobTitle": job_title, "description": description, "body": body }),
        )
        .await?;
    }
    discuss(
        requests,
        "createCustomSkill",
        json!({
            "skillId": "release-checklist",
            "name": "Release checklist",
            "description": "Use when preparing a release: the ordered checks and who signs each one.",
            "files": [{
                "relativePath": "SKILL.md",
                "contents": "---\nname: Release checklist\ndescription: Use when preparing a release.\n---\n# Release checklist\n\n1. Run the validation build.\n2. Update the changelog.\n3. Tag the release.\n",
            }],
        }),
    )
    .await?;
    discuss(
        requests,
        "createCustomTeam",
        json!({
            "leaderId": "release-captain",
            "displayName": "Release crew",
            "followers": ["docs-editor"],
            "skills": ["release-checklist"],
        }),
    )
    .await?;
    Ok(())
}

async fn discuss(requests: &BusRpcContext, name: &str, input: Value) -> Result<Value, YachError> {
    let operation = discuss_context_operation(name)
        .ok_or_else(|| QaError::Session(format!("Discuss has no operation named {name}")))?;
    (operation.dispatch)(requests.clone(), input).await
}

/// Saves two permission sets and assigns one to the Showcase Team.
async fn permission_sets(requests: &BusRpcContext, backend: &YachBackend) -> Result<(), YachError> {
    let sets = [
        (
            "Read only",
            json!({ "edit": "deny", "bash": "deny", "webfetch": "ask" }),
        ),
        (
            "Careful writer",
            json!({ "edit": "allow", "bash": { "*": "ask", "git status": "allow", "git diff *": "allow" } }),
        ),
    ];
    let mut created: Vec<String> = Vec::new();
    for (name, payload) in sets {
        let set_id = dispatch_create_workshop_permission_set(
            requests,
            CreateWorkshopPermissionSetInput {
                name: name.to_owned(),
                harness: PROVIDER.to_owned(),
                payload,
            },
        )
        .await?
        .set_id;
        created.push(set_id);
    }
    let Some(set_id) = created.pop() else {
        return Ok(());
    };
    backend
        .workshop_sudo_service()
        .attach_workshop_permission_set(AttachWorkshopPermissionSetInput {
            target: PermissionTarget::Team {
                team_id: TEAM.to_owned(),
            },
            harness: PROVIDER.to_owned(),
            set_id,
            revision: 1,
            position: 0,
        })
        .await?;
    Ok(())
}

/// Launches a ticket on a second registered ACP provider (`codex`) for cross-harness `@` cross-talk QA.
async fn seed_peer_harness_ticket(seeding: &Seeding<'_>) -> Result<hades::ticket::TicketId, YachError> {
    let ticket_id = dispatch_create_just_do_it(
        seeding.requests,
        CreateJustDoItInput {
            chat: Some(NewChatLaunch {
                provider: PEER_PROVIDER.to_owned(),
                choice: NewChatChoice::Team(TEAM.to_owned()),
            }),
            project_id: seeding.project.0.clone(),
            title: PEER_TICKET_TITLE.to_owned(),
            creation_key: Some(PEER_TICKET_TITLE.to_owned()),
            work_instruction: Some(PEER_TICKET_PROMPT.to_owned()),
        },
    )
    .await?
    .ticket
    .id;
    dispatch_launch_current_stage(
        seeding.requests,
        LaunchCurrentStageInput {
            ticket_id: ticket_id.clone(),
        },
    )
    .await?;
    wait_for_turn(&seeding.done(), PEER_TICKET_PROMPT).await?;
    Ok(ticket_id)
}

/// Seeds an active Debate room with one agent proposal waiting on the user's agreement vote.
async fn seed_debate_room(seeding: &Seeding<'_>) -> Result<DebateRoomId, YachError> {
    let tickets = dispatch_list_tickets(
        seeding.requests,
        ListTicketsInput {
            project_id: Some(seeding.project.0.clone()),
        },
    )
    .await?
    .tickets;
    let participant = tickets
        .into_iter()
        .find(|ticket| ticket.title == "Review how this project works")
        .ok_or_else(|| QaError::Session("Review how this project works ticket missing".to_owned()))?;
    let session_id = ticket_session(seeding.requests, participant.id).await?;
    let policy = DebateRolePolicy {
        roles: vec![DebateRole {
            name: "reviewer".to_owned(),
            includes_user: true,
        }],
        rules: vec![DebateRoleRule {
            role: "reviewer".to_owned(),
            required: 2,
        }],
        combinator: DebatePolicyCombinator::All,
    };
    let mut config = DebateRoomConfig::new(1, policy.clone());
    config.disagreement = policy;
    config.mic_timeout_secs = 30;
    config.max_live_proposals = 2;
    config.min_completed_speaks = 1;
    let room_id = seeding
        .backend
        .debate_sudo_service()
        .setup_room(SetupRoomInput {
            question: DEBATE_QUESTION.to_owned(),
            config,
            participants: vec![DebateParticipantSelection {
                label: "Review how this project works".to_owned(),
                roles: vec!["reviewer".to_owned()],
                session: DebateParticipantSession::Reuse { session_id },
            }],
        })
        .await?
        .room_id;
    wait_for_turn(&seeding.done(), DEBATE_PROMPT_MATCH).await?;
    Ok(room_id)
}

async fn ticket_session(
    requests: &BusRpcContext,
    ticket_id: hades::ticket::TicketId,
) -> Result<DiscussSessionId, YachError> {
    let detail = dispatch_get_ticket(requests, GetTicketInput { ticket_id })
        .await?
        .ticket;
    detail
        .entries
        .iter()
        .find(|entry| entry.stage_number == detail.current_stage)
        .and_then(|entry| entry.session_id)
        .ok_or_else(|| QaError::Session(format!("{} has no active stage session", detail.title)).into())
}

async fn pin_chat_tabs(
    requests: &BusRpcContext,
    reviewed: &hades::ticket::TicketId,
    peer: &hades::ticket::TicketId,
    debate_room: DebateRoomId,
) -> Result<(), YachError> {
    let reviewed_session = ticket_session(requests, reviewed.clone()).await?;
    let peer_session = ticket_session(requests, peer.clone()).await?;
    let mut settings = load_chat_provider_settings(requests)
        .await
        .map_err(ConfigError::from)?;
    let existing = HashSet::from([reviewed_session, peer_session]);
    settings.open_tabs = vec![reviewed_session, peer_session];
    settings.selected_tab = Some(reviewed_session);
    settings.debate_tabs = vec![debate_room];
    settings.supervised_debates = vec![debate_room];
    settings.selected_debate = None;
    save_chat_tabs(requests, &settings, &existing).await
}
