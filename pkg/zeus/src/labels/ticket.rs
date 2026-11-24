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
        CurrentFactText::SonyaConversation => FACT_SONYA_CONVERSATION,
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
pub(crate) const ARCHIVE_CONFIRM_BODY: &str = "Remove this finished ticket from all ticket lists permanently. Its retained history becomes read-only. This cannot be undone.";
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
pub(crate) const FACT_SONYA_CONVERSATION: &str = "The conversation with Sonya is ongoing.";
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
pub(crate) const RECORD_LANDING_MISSING: &str = "Git only, record not loaded: a landing record is missing.";
pub(crate) const RECORD_LANDING_UNREADABLE: &str = "Git only, record not loaded: a landing record is unreadable.";
pub(crate) const RECORD_OBJECT_UNAVAILABLE: &str = "A recorded Git commit or its root tree is unavailable.";
pub(crate) const RECORD_OLDER: &str = "Older record: its schema is not understood.";
pub(crate) const RECORD_ROOT_UNAVAILABLE: &str =
    "The recorded workspace root is unavailable or does not belong to this project.";
pub(crate) const RECORD_SHAPE_UNAVAILABLE: &str =
    "Git only, record not loaded: the ticket shape file is missing or unreadable.";

pub(crate) const ARCHIVED_RECORD: &str = "Archived execution · read only";
