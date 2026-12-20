//! The questions only the phone asks its host. What both interfaces ask is `hermes::shared`,
//! re-exported here; either way the store holds the answer under its owner, so a screen
//! draws from what is held and asks again when the owner's change is announced.

use corv::{
    ConfigOptionsOutput, DiscussSessionId, DiscussTranscriptCursor, DiscussTranscriptPage, GetConfigOptionsInput,
    GetSessionModesInput, LoadSessionInput, SessionLoadOutput,
};
use hades::project::{BuildTargetMachine, SetupHook, WorkspaceSetupCommand, WorkspaceSetupListedOutput};
use hades::ticket::{BuildRun, TicketId};
use hermes::{BusError, Call, CallSuccess, Held, Operations, PipeClient, Scope, Store};
use uuid::Uuid;

pub(crate) use hermes::shared::{
    builds, bundle, document, document_versions, review, reviews, scopes, sessions, stage_task, stage_tasks,
    workbook_schema, workbooks, workspace_setup,
};

/// A question the phone alone asks, read from its host.
pub(crate) type Question<T> = Held<T, BusError>;

/// The input of an operation that takes none, where Corv exports no input type.
#[derive(serde::Serialize)]
struct NoInput {}

/// The host's reply to `getSessionModes`.
#[derive(serde::Deserialize)]
pub(crate) struct SessionModes {
    pub(crate) modes: Option<corv::DiscussSessionModes>,
}

/// The host's reply to `listTeamCatalog`.
#[derive(serde::Deserialize)]
pub(crate) struct TeamCatalog {
    pub(crate) entries: Vec<CatalogTeam>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogTeam {
    pub(crate) leader_id: String,
    pub(crate) name: Option<String>,
    pub(crate) definition_kind: String,
}

fn discuss() -> Operations {
    corv::discuss_operation_descriptors_with_root_error()
}

/// The setup commands still awaiting approval; background commands need none.
pub(crate) fn pending_setup(setup: &WorkspaceSetupListedOutput) -> impl Iterator<Item = &WorkspaceSetupCommand> {
    setup
        .commands
        .iter()
        .filter(|command| command.hook != SetupHook::Background && !command.approved)
}

/// A conversation's saved turns before `before`, or its latest page.
pub(crate) fn session_page(
    session: DiscussSessionId,
    before: Option<DiscussTranscriptCursor>,
) -> Question<SessionLoadOutput> {
    let detail = serde_json::to_string(&before).unwrap_or_default();
    let input = LoadSessionInput {
        discuss_session_id: session,
        page: Some(DiscussTranscriptPage {
            part_limit: 100,
            before,
        }),
    };
    Held::on_host(
        (Scope::Transcript, session.to_string(), detail),
        discuss,
        "loadSession",
        input,
    )
}

pub(crate) fn config_options(session: DiscussSessionId) -> Question<ConfigOptionsOutput> {
    let input = GetConfigOptionsInput {
        discuss_session_id: session,
    };
    Held::on_host(
        (Scope::Sessions, session.to_string(), "options".to_owned()),
        discuss,
        "getConfigOptions",
        input,
    )
}

pub(crate) fn session_modes(session: DiscussSessionId) -> Question<SessionModes> {
    let input = GetSessionModesInput {
        discuss_session_id: session,
    };
    Held::on_host(
        (Scope::Sessions, session.to_string(), "modes".to_owned()),
        discuss,
        "getSessionModes",
        input,
    )
}

pub(crate) fn team_catalog() -> Question<TeamCatalog> {
    Held::on_host(
        (Scope::Sessions, String::new(), "teams".to_owned()),
        discuss,
        "listTeamCatalog",
        NoInput {},
    )
}

/// The runs and capability answer returned together by the host.
pub(crate) struct BuildRunsAnswer {
    pub(crate) runs: Vec<BuildRun>,
    pub(crate) targets: Option<Vec<BuildTargetMachine>>,
}

/// A lookup of targets from the retained build-runs answer, without another host request.
pub(crate) struct BuildTargets<'a>(&'a TicketId);

impl BuildTargets<'_> {
    pub(crate) fn held(&self, store: &Store) -> Option<Vec<BuildTargetMachine>> {
        build_runs(self.0, None)
            .held(store)
            .and_then(|answer| answer.targets.clone())
    }
}

pub(crate) fn build_targets(ticket: &TicketId) -> BuildTargets<'_> {
    BuildTargets(ticket)
}

/// A ticket's build runs, read over the pipe because the bus does not publish them. Without
/// a client the question can only be looked up, not read.
pub(crate) fn build_runs(ticket: &TicketId, client: Option<&PipeClient>) -> Question<BuildRunsAnswer> {
    let (client, ticket_id) = (client.cloned(), ticket.clone());
    Held::read_by((Scope::Ticket, ticket.0.clone(), "runs".to_owned()), async move {
        match client
            .ok_or(None)?
            .request(Call::ListBuildRuns {
                ticket_id,
                remote_builds: true,
            })
            .await
        {
            Ok(CallSuccess::BuildRuns { runs, targets }) => Ok(BuildRunsAnswer { runs, targets }),
            _ => Err(None),
        }
    })
}

pub(crate) fn build_run(ticket: &TicketId, run_id: Uuid, client: Option<&PipeClient>) -> Question<BuildRun> {
    let client = client.cloned();
    let key = (Scope::Ticket, ticket.0.clone(), ["run", &run_id.to_string()].join(":"));
    Held::read_by(key, async move {
        match client
            .ok_or(None)?
            .request(Call::ReadBuildRun { run_id })
            .await
        {
            Ok(CallSuccess::BuildRun { run }) => Ok(run),
            _ => Err(None),
        }
    })
}
