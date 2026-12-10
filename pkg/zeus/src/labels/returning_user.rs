//! Returning-user setup text.

pub(crate) const TITLE: &str = "Welcome to Yach";
pub(crate) const NEW: &str = "I'm new to Yach";
pub(crate) const RETURNING: &str = "I'm a Yach user";
pub(crate) const INVITE_TITLE: &str = "Connect your other machine";
pub(crate) const INVITE: &str = "Invitation code";
pub(crate) const CONNECT: &str = "Connect";
pub(crate) const BACK: &str = "Back";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const BUSY: &str = "Connecting…";
pub(crate) const INVALID: &str = "This invitation is invalid.";
pub(crate) const FAILED: &str = "Pairing could not be completed. Try again.";
pub(crate) const CONFIRM: &str = "Verify this machine before confirming trust:";
pub(crate) const CONFIRM_BUTTON: &str = "Confirm trust";
pub(crate) const IMPORT_PENDING: &str = "Pairing is staged. Restart Yach to complete adoption and continue to import.";
pub(crate) const RESTART: &str = "Quit Yach";
pub(crate) const IMPORT_TITLE: &str = "Import from your other machine";
pub(crate) const IMPORT_INSTRUCTIONS: &str =
    "Enter a local folder for each project, or decline it. Yach does not search your disk.";
pub(crate) const FOLDER: &str = "Local project folder";
pub(crate) const DECLINE: &str = "Decline";
pub(crate) const MAP: &str = "Map project";
pub(crate) const IMPORT: &str = "Import";
pub(crate) const CONTINUE: &str = "Continue";
pub(crate) const LOADING: &str = "Loading projects…";
pub(crate) const IMPORTING: &str = "Importing…";
pub(crate) const NO_PROJECTS: &str = "No projects found.";
pub(crate) const PROJECTS_FAILED: &str = "Projects could not be loaded.";
pub(crate) const IMPORT_FAILED: &str = "Import could not be completed.";
pub(crate) const CLEAR_FAILED: &str = "Could not finish setup. Try again.";
pub(crate) const NEED_FOLDERS: &str = "Enter a folder or decline each project.";
pub(crate) const SUMMARY: &str = "Import summary";
pub(crate) const IMPORTED: &str = "Imported";
pub(crate) const ALREADY_PRESENT: &str = "Already present";
pub(crate) const DECLINED: &str = "Declined";
pub(crate) const FAILED_IMPORT: &str = "Failed";
pub(crate) const UNTOUCHED: &str = "Some references were left untouched";

pub(crate) fn kind(kind: hades::project::ProfileImportKind) -> &'static str {
    use hades::project::ProfileImportKind::*;
    match kind {
        StageSets => "Stage sets",
        ReviewSchemas => "Review schemas",
        Builds => "Builds",
        PermissionSets => "Permission sets",
        TaskSchemas => "Task schemas",
        TaskLists => "Task lists",
        WorkbookSchemas => "Workbook schemas",
        GlobalWorkbooks => "Global workbooks",
        SavedResponses => "Saved responses",
        CustomAgents => "Custom agents",
        CustomSkills => "Custom skills",
        PortableSettings => "Portable settings",
    }
}

pub(crate) fn failure(reason: hades::project::ProfileImportFailure) -> &'static str {
    use hades::project::ProfileImportFailure::*;
    match reason {
        Unavailable => "This import is unavailable.",
        PreviousAttemptInterrupted => "A previous attempt was interrupted; it was not repeated.",
        TooLarge => "The data exceeds the import limit.",
        ReadFailed => "The data could not be read.",
        SaveFailed => "The data could not be saved.",
    }
}

pub(crate) fn result(name: &str, status: &str) -> String {
    format!("{name} · {status}")
}
pub(crate) fn result_reason(name: &str, reason: &str) -> String {
    format!("{name} · {FAILED_IMPORT}: {reason}")
}
pub(crate) fn item_name(kind: &str, id: &str) -> String {
    format!("{kind} · {id}")
}
pub(crate) fn ticket_results(imported: usize, present: usize, rejected: usize) -> String {
    format!("Tickets: {imported} imported · {present} already present · {rejected} not imported")
}
