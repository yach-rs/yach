pub(crate) fn current_fact(text: hades::ticket::CurrentFactText, uncertain: bool) -> String {
    use hades::ticket::CurrentFactText;
    let text = match text {
        CurrentFactText::Archived => ARCHIVED_RECORD,
        CurrentFactText::SetupApproval => FACT_SETUP_APPROVAL,
        CurrentFactText::WorkFailed => FACT_WORK_FAILED,
        CurrentFactText::Closed => FACT_CLOSED,
        CurrentFactText::Cancelling => FACT_CANCELLING,
        CurrentFactText::Settling => FACT_SETTLING,
        CurrentFactText::ReviewBlocked => FACT_REVIEW_BLOCKED,
        CurrentFactText::Approval => FACT_APPROVAL,
        CurrentFactText::Working => FACT_WORKING,
        CurrentFactText::Waiting => FACT_WAITING,
        CurrentFactText::LandingLost => FACT_LANDING_LOST,
        CurrentFactText::LaunchFailed => FACT_LAUNCH_FAILED,
        CurrentFactText::LandingPending => FACT_LANDING_PENDING,
        CurrentFactText::SessionDisconnected => FACT_SESSION_DISCONNECTED,
    };
    if uncertain {
        instruction_uncertain_fact(text)
    } else {
        text.to_owned()
    }
}

pub(crate) fn platform_permission(permission: hades::ticket::PlatformPermission) -> &'static str {
    use hades::ticket::PlatformPermission;
    match permission {
        PlatformPermission::ReadOnly => PERMISSION_READ_ONLY,
        PlatformPermission::Build => PERMISSION_BUILD,
        PlatformPermission::ForgeWrite => PERMISSION_FORGE_WRITE,
        PlatformPermission::RegistryPublish => PERMISSION_REGISTRY_PUBLISH,
        PlatformPermission::DestructiveGit => PERMISSION_DESTRUCTIVE_GIT,
    }
}

pub(crate) fn landing_note(note: &hades::ticket::LandingNote) -> String {
    use hades::ticket::LandingNote;
    match note {
        LandingNote::Lost => LANDING_LOST.to_owned(),
        LandingNote::HandoffPending => LANDING_HANDOFF_PENDING.to_owned(),
        LandingNote::Required => LANDING_REQUIRED.to_owned(),
        LandingNote::LaunchFailed => LAUNCH_START_FAILED.to_owned(),
        LandingNote::External(text) => text.clone(),
    }
}

pub(crate) fn record_note(note: hades::ticket::RecordNote) -> &'static str {
    use hades::ticket::RecordNote;
    match note {
        RecordNote::LandingMissing => RECORD_LANDING_MISSING,
        RecordNote::LandingUnreadable => RECORD_LANDING_UNREADABLE,
        RecordNote::RootUnavailable => RECORD_ROOT_UNAVAILABLE,
        RecordNote::ObjectUnavailable => RECORD_OBJECT_UNAVAILABLE,
        RecordNote::ChainUnavailable => RECORD_CHAIN_UNAVAILABLE,
        RecordNote::ShapeUnavailable => RECORD_SHAPE_UNAVAILABLE,
        RecordNote::Older => RECORD_OLDER,
        RecordNote::CaptureAbsent => RECORD_CAPTURE_ABSENT,
    }
}
pub(crate) const ARCHIVE_TICKET: &str = "Archive ticket";
pub(crate) const ARCHIVE: &str = "Archive";
pub(crate) const REOPEN: &str = "Reopen";
pub(crate) const REOPEN_TICKET: &str = "Reopen ticket";
pub(crate) const REOPEN_FAILED: &str = "The ticket could not be reopened. Try again.";
pub(crate) const REOPEN_NO_PROVIDER: &str = "Choose a harness for Sonya before reopening the ticket.";
pub(crate) const ARCHIVE_CONFIRM_TITLE: &str = "Archive this ticket?";
pub(crate) const ARCHIVE_CONFIRM_BODY: &str = "Hide this ticket from all ticket lists and permanently remove its chats from Yach. The ticket's remaining history becomes read-only. This cannot be undone.";
pub(crate) const ARCHIVE_FAILED: &str = "The ticket could not be archived. Try again.";
pub(crate) const CANCEL_TICKET: &str = "Cancel ticket";
pub(crate) const CANCEL_CONFIRM_TITLE: &str = "Cancel this ticket?";
pub(crate) const CANCEL_CONFIRM_BODY: &str = "Stop any work still running and close the ticket. Phases that have not started never will. You can archive it afterwards.";
pub(crate) const CANCEL_KEEP: &str = "Keep ticket";
pub(crate) const CANCEL_FAILED: &str = "The ticket could not be cancelled. Try again.";
pub(crate) const CONTEXT_PLAIN_SESSION_LIMITATION: &str = "Context not delivered to plain provider sessions";
pub(crate) const REFRESH_BASE: &str = "Refresh base";
pub(crate) const REFRESH_BASE_FAILED: &str =
    "The base could not be refreshed. Check the remote placement and try again.";
pub(crate) const REFRESH_BASE_SAVED: &str = "Base refreshed.";
pub(crate) const FACT_APPROVAL: &str = "The completed work is waiting for your approval.";
pub(crate) const FACT_REVIEW_BLOCKED: &str = "Review is blocked; your decision is needed.";
pub(crate) const FACT_CLOSED: &str = "The ticket is closed.";
pub(crate) const FACT_LANDING_LOST: &str =
    "This phase's work was lost and can't land. Archive the ticket to put it away.";
pub(crate) const FACT_LAUNCH_FAILED: &str = "This phase couldn't start.";
pub(crate) const FACT_LANDING_PENDING: &str = "This phase's work hasn't landed yet; Yach keeps retrying.";
pub(crate) const FACT_SESSION_DISCONNECTED: &str = "This phase's session disconnected. Reconnect it to carry on.";
pub(crate) const FACT_WORK_FAILED: &str = "This phase's work failed.";
pub(crate) const FACT_SETTLING: &str = "The declined work is settling.";
pub(crate) const FACT_CANCELLING: &str = "Cancellation is pending while running work settles.";
pub(crate) const FACT_WAITING: &str = "The ticket is waiting for work.";
pub(crate) const FACT_WORKING: &str = "The flow is working.";
pub(crate) fn instruction_uncertain_fact(fact: &str) -> String {
    format!("{fact} Instruction delivery uncertain — send it from the chat if needed.")
}
pub(crate) const FACT_SETUP_APPROVAL: &str = "This phase is waiting for you to approve its workspace setup.";
pub(crate) const LANDING_REQUIRED: &str = "The previous phase has no available landed work.";
pub(crate) const LANDING_HANDOFF_PENDING: &str = "Project has not confirmed the landing yet; it will be retried.";
pub(crate) const LAUNCH_START_FAILED: &str = "The phase could not be started.";
pub(crate) const LANDING_LOST: &str =
    "This phase's work cannot land: the repository holding its commits no longer has them.";
pub(crate) const PERMISSION_BUILD: &str = "Build";
pub(crate) const PERMISSION_DESTRUCTIVE_GIT: &str = "Destructive Git";
pub(crate) const PERMISSION_FORGE_WRITE: &str = "Forge write";
pub(crate) const PERMISSION_READ_ONLY: &str = "Read only";
pub(crate) const PERMISSION_REGISTRY_PUBLISH: &str = "Registry publish";
pub(crate) const RECORD_CAPTURE_ABSENT: &str = "The landing did not capture canvas scripts or slot data.";
pub(crate) const RECORD_CHAIN_UNAVAILABLE: &str =
    "The recorded workspace chain does not connect to the previous landing.";
pub(crate) const RECORD_COLUMN_UNSUPPORTED: &str = "This column cannot be displayed with the current Arrow renderer.";
pub(crate) fn record_column_error(error: &hades::project::RecordColumnError) -> &'static str {
    match error {
        hades::project::RecordColumnError::Unsupported => RECORD_COLUMN_UNSUPPORTED,
    }
}
pub(crate) const RECORD_LANDING_MISSING: &str = "A landing record is missing.";
pub(crate) const RECORD_LANDING_UNREADABLE: &str = "A landing record is unreadable.";
pub(crate) const RECORD_OBJECT_UNAVAILABLE: &str = "A recorded Git commit or its root tree is unavailable.";
pub(crate) const RECORD_OLDER: &str = "Older record: its schema is not understood.";
pub(crate) const RECORD_ROOT_UNAVAILABLE: &str =
    "The recorded workspace root is unavailable or does not belong to this project.";
pub(crate) const RECORD_SHAPE_UNAVAILABLE: &str = "The ticket shape file is missing or unreadable.";

pub(crate) const ARCHIVED_RECORD: &str = "Archived execution · read only";

pub(crate) const BUNDLE_LOADING: &str = "Loading context bundle…";
pub(crate) const BUNDLE_FAILED: &str = "The context bundle could not be read.";
pub(crate) const BUNDLE_UNATTACHED: &str = "No bundle schema for this ticket's project";
pub(crate) const BUNDLE_SCHEMA_POINTER: &str = "Find schemas in Workshop → Context → Schemas.";
pub(crate) const BUNDLE_UNAVAILABLE: &str = "This ticket's bundle schema is unavailable.";
pub(crate) const BUNDLE_TITLE: &str = "Context bundle";
pub(crate) const BUNDLE_OTHER: &str = "Other";
pub(crate) fn bundle_estimate(size: i64) -> String {
    format!("~{size} tokens (estimate)")
}
pub(crate) fn bundle_version(version: i64) -> String {
    format!("v{version}")
}
pub(crate) fn bundle_filing(agent: &str, provider: &str, time: i64) -> String {
    format!("Filed by {agent} ({provider}) · {time}")
}
pub(crate) const BUNDLE_BACK: &str = "← Bundle";
pub(crate) const DOCUMENT_LOADING: &str = "Loading document…";
pub(crate) const DOCUMENT_FAILED: &str = "The document could not be read.";
pub(crate) const DOCUMENT_COMPARE: &str = "Compare";
pub(crate) const DOCUMENT_ASK_SONYA: &str = "Ask Sonya";
pub(crate) const DOCUMENT_READ_PAGE: &str = "Read on the ticket page ›";
pub(crate) const DOCUMENT_WITH_TICKET: &str = "With the ticket";
pub(crate) const DOCUMENT_IN_PROJECT: &str = "In project docs";
pub(crate) const DOCUMENT_PATH_UNAVAILABLE: &str = "Vault path unavailable";
pub(crate) const DOCUMENT_WRITE_FAILED: &str = "Latest project-file write failed";
pub(crate) const DOCUMENT_WRITE_SUCCEEDED: &str = "Latest project-file write succeeded";
pub(crate) fn document_project_revision(revision: i64) -> String {
    format!("Last successful project-file revision: v{revision}")
}
pub(crate) fn document_write_failure(error: &str, at: i64) -> String {
    format!("Latest project-file write failed · {at} · {error}")
}
pub(crate) fn document_ask(title: &str) -> String {
    format!("Please help me with the ticket document ‘{title}’.")
}
pub(crate) fn document_breakdown(kind: &str, title: &str, size: i64) -> String {
    format!("{kind} · {title} · ~{size} tokens (estimate)")
}
