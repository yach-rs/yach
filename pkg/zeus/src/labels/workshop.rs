// --- domain errors (subtask 02) ---
// --- bill evidence (subtask 14) ---
pub(crate) const DISPATCH: &str = "Workshop dispatch failed";
// --- links (subtask 07) ---
// --- tasks apply (subtask 09) ---
// --- publication apply (subtask 10) ---
// --- stages apply (subtask 08) ---
// --- researchers (subtask 03) ---
pub(crate) const PHASE_RESEARCHER_NAME: &str = "Phase researcher";
pub(crate) const CONTEXT_RESEARCHER_NAME: &str = "Context researcher";
pub(crate) const MACHINES_RESEARCHER_NAME: &str = "Machines researcher";
// --- readiness (subtask 04) ---
// --- context delivery (subtask 11) ---
pub(crate) const CONTEXT_DELIVERY_UNAVAILABLE: &str = "Context delivery is unavailable";
// --- trials (subtask 05) ---
// --- acceptance (subtask 07) ---
// --- publication trial (subtask 06) ---

// --- review fixes ---

// --- navigation and shell (subtask 15) ---
pub(crate) const TITLE: &str = "Workshop";
pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const STAGES: &str = "Phases";
pub(crate) const ROUTINES: &str = "Routines";
pub(crate) const PUBLICATION: &str = "Publication";
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const WORKBOOK_EDITOR_UNAVAILABLE: &str = "This editor is unavailable.";
pub(crate) const WORKBOOK_NOTE: &str =
    "A schema names the entries a ticket workbook holds. Each phase chooses which it writes and which it only reads.";
pub(crate) const WORKBOOK_ADD_ENTRY: &str = "+ Add entry";
pub(crate) const WORKBOOK_EDIT: &str = "Edit schema";
pub(crate) const WORKBOOK_KIND: &str = "Kind";
pub(crate) const WORKBOOK_ENABLED: &str = "Enabled";
pub(crate) const WORKBOOK_REPEATS: &str = "Repeats";
pub(crate) const WORKBOOK_DESCRIPTION: &str = "Description";
pub(crate) const CONTEXT_PROMOTE: &str = "Promote to…";
pub(crate) const CONTEXT_PERSONAL: &str = "Personal vault";
pub(crate) const CONTEXT_BACK_TO_VAULTS: &str = "All vaults";
pub(crate) const CONTEXT_PROMOTION_FAILED: &str = "Could not promote the document.";
pub(crate) const CONTEXT_PROMOTION_DONE: &str = "Document promoted.";
pub(crate) const CONTEXT_SEARCH: &str = "Search vaults";
pub(crate) const CONTEXT_SEARCH_SIMILARITY: &str = "Similarity";
pub(crate) const CONTEXT_SEARCH_FRONT_MATTER: &str = "Front matter";
pub(crate) const CONTEXT_SEARCH_FULL_TEXT: &str = "Full text";
pub(crate) const CONTEXT_SEARCH_SIMILARITY_HELP: &str = "Matches by term similarity.";
pub(crate) const CONTEXT_SEARCH_FRONT_MATTER_HELP: &str = "Exact front-matter matching; enter key=value.";
pub(crate) const CONTEXT_SEARCH_FULL_TEXT_HELP: &str = "Word-level matching with typo tolerance.";
pub(crate) const CONTEXT_SEARCH_INVALID: &str = "Enter a front-matter key and value separated by =.";
pub(crate) const CONTEXT_SEARCH_UNAVAILABLE: &str = "Vault unavailable.";

pub(crate) const CONTEXT_SEARCH_CLOSE: &str = "Close search";
pub(crate) const CONTEXT_SEARCH_EMPTY: &str = "No matching documents.";
pub(crate) const CONTEXT_VAULTS: &str = "Vaults";
pub(crate) const CONTEXT_VAULTS_LOADING: &str = "Reading vaults…";
pub(crate) const CONTEXT_PROJECT_VAULT: &str = "Project vault";
pub(crate) const CONTEXT_PERSONAL_KIND: &str = "Yours, across every project";
pub(crate) const CONTEXT_DOCUMENTS_UNAVAILABLE: &str = "Documents can't be counted";
pub(crate) const CONTEXT_PROMOTE_TO: &str = "Promote to";
pub(crate) const CONTEXT_NONE: &str = "None yet.";
pub(crate) const CONTEXT_GLOBAL_WORKBOOKS: &str = "Global";
pub(crate) const WORKBOOK_SCHEMA_NEW: &str = "New schema";
pub(crate) const WORKBOOK_GLOBAL_NEW: &str = "New workbook";
pub(crate) const GLOBAL_WORKBOOKS: &str = "Global workbooks";
pub(crate) const TICKET_WORKBOOKS: &str = "Ticket workbooks";
pub(crate) fn workbook_schema_revision(revision: i64) -> String {
    format!("revision {revision}")
}
pub(crate) const WORKBOOK_SELECT: &str = "Choose a schema, or start one from a template.";
pub(crate) const WORKBOOK_ENTRY_OFF: &str = "Off";
pub(crate) const WORKBOOK_NAME: &str = "Name";
pub(crate) const WORKBOOK_ENTRIES: &str = "Entries";
pub(crate) fn context_vault_total(count: &str) -> String {
    format!("{count} vaults")
}
pub(crate) fn context_documents(count: &str) -> String {
    format!("{count} documents")
}
pub(crate) fn workbook_document_count(count: usize) -> String {
    let noun = if count == 1 { "document" } else { "documents" };
    format!("{count} {noun}")
}
pub(crate) const TERRAIN: &str = "Machines";
pub(crate) const PHASES: &str = "Phases";
pub(crate) const MACHINES: &str = "Machines";
pub(crate) const MANAGE: &str = "Manage";
pub(crate) const MANAGE_OPENING: &str = "Opening the researcher…";
pub(crate) const MANAGE_RETRY: &str = "Try again";
pub(crate) const TEAM_AGENTS: &str = "Agents";
pub(crate) const LIBRARY_SEARCH: &str = "Search";
pub(crate) const LIBRARY_NEW: &str = "New";
pub(crate) const PHASES_FILTER_ALL: &str = "All";
pub(crate) const PHASES_FILTER: &str = "Filter phases by state";
pub(crate) const WORKBOOKS_SIDEBAR: &str = "Workbooks";
pub(crate) const WORKBOOK_CUSTOM: &str = "Custom";
pub(crate) const LIBRARY_NO_MATCHES: &str = "No matching items.";
pub(crate) const LIBRARY_ORDER_FAILED: &str = "Could not load or save this list’s order.";
pub(crate) const LIBRARY_CARD_ACTIONS: &str = "Item actions";
pub(crate) const LIBRARY_MOVE_UP: &str = "Move up";
pub(crate) const LIBRARY_MOVE_DOWN: &str = "Move down";

pub(crate) fn library_date(millis: i64) -> Option<String> {
    use chrono::{Datelike as _, Local};

    let date = chrono::DateTime::from_timestamp_millis(millis)?.with_timezone(&Local);
    let pattern = if date.year() == Local::now().year() {
        "%b %-d"
    } else {
        "%b %-d, %Y"
    };
    Some(date.format(pattern).to_string())
}
pub(crate) const TEAM_TEAMS: &str = "Teams";
pub(crate) const TEAM_NEW_GROUP: &str = "New team";
pub(crate) const TEAM_CREATE_GROUP: &str = "Create team";
pub(crate) const TEAM_INSTALLATION: &str = "Installed for";
pub(crate) const TEAM_NOT_INSTALLED: &str = "Not installed";
pub(crate) const TEAM_UNINSTALL: &str = "Uninstall";
pub(crate) const TEAM_LEADER: &str = "Leader";
pub(crate) const TEAM_ROLE_FOLLOWER: &str = "Follower";
pub(crate) const TEAM_SUBAGENT: &str = "Subagent";
pub(crate) const TEAM_SUBAGENTS: &str = "Subagents";
pub(crate) const TEAM_CHOOSE_LEADER: &str = "Choose a leader";
pub(crate) const TEAM_CANCEL: &str = "Cancel";
pub(crate) const TEAM_MODEL_DEFAULT: &str = "Provider default";
pub(crate) const TEAM_MODELS_UNAVAILABLE: &str = "The provider has not advertised model choices.";
pub(crate) const TEAM_CHANGE_FAILED: &str = "Could not update the team. Try again.";
pub(crate) const TEAM_INSTALL_WARNINGS: &str = "Team updated, but some previous files could not be removed.";
pub(crate) const TEAM_SKILLS: &str = "Skills";
pub(crate) const TEAM_RESPONSES: &str = "Commands";
pub(crate) const TEAM_RESPONSE_NEW: &str = "New command";
pub(crate) const TEAM_RESPONSE_MESSAGE: &str = "Message";
pub(crate) const TEAM_RESPONSE_DESCRIPTION: &str = "Description (optional)";
pub(crate) const TEAM_RESPONSE_DESCRIPTION_HINT: &str = "When to use this response";
pub(crate) const TEAM_RESPONSE_DELETE: &str = "Delete";
pub(crate) const TEAM_RESPONSE_NAME_BLANK: &str = "Enter a name.";
pub(crate) const TEAM_RESPONSE_MESSAGE_BLANK: &str = "Enter a message.";
pub(crate) const TEAM_RESPONSE_FAILED: &str = "Commands could not be loaded or saved. Try again.";
pub(crate) const TEAM_RESPONSE_NOT_FOUND: &str = "This command no longer exists.";
pub(crate) const TEAM_RESPONSE_INVALID: &str = "Command data is invalid.";
pub(crate) const TEAM_IMPORT: &str = "Import from URL";
pub(crate) const TEAM_NEW: &str = "New from markdown";
pub(crate) const TEAM_NEW_AGENT: &str = "New Agent";
pub(crate) const TEAM_NEW_SKILL: &str = "New Skill";
pub(crate) const TEAM_FROM_SCRATCH: &str = "From Scratch";
pub(crate) const TEAM_FROM_URL: &str = "From URL";
pub(crate) const TEAM_REMOVE_ASSET: &str = "Remove";
pub(crate) const TEAM_REMOVE_FAILED: &str = "Could not remove this item. Try again.";
pub(crate) const TEAM_EMPTY: &str = "Nothing here yet.";
pub(crate) const TEAM_SELECT: &str = "Choose an entry to view it.";
pub(crate) const TEAM_INTAKE_KIND: &str = "Kind";
pub(crate) const TEAM_INTAKE_AGENT: &str = "Agent";
pub(crate) const TEAM_INTAKE_SKILL: &str = "Skill";
pub(crate) const TEAM_INTAKE_URL: &str = "URL";
pub(crate) const TEAM_INTAKE_OPTIONAL_ID: &str = "ID (optional)";
pub(crate) const TEAM_INTAKE_PROVIDER: &str = "Provider";
pub(crate) const TEAM_INTAKE_NO_PROVIDER: &str = "Choose an available provider before saving.";
pub(crate) const TEAM_INTAKE_UNAVAILABLE: &str = "Import is unavailable.";
pub(crate) const TEAM_INTAKE_LIST_UNAVAILABLE: &str = "Custom assets could not be loaded. Close and try again.";
pub(crate) const TEAM_INTAKE_IMPORT_FAILED: &str = "The URL could not be fetched or its content could not be imported.";
pub(crate) const TEAM_INTAKE_FETCH_FAILED: &str = "The URL could not be fetched.";
pub(crate) const TEAM_INTAKE_PARSE_FAILED: &str = "The imported Markdown could not be parsed.";
pub(crate) const TEAM_INTAKE_BUNDLE_FAILED: &str = "The imported skill bundle is invalid.";
pub(crate) const TEAM_INTAKE_BLOCKED: &str = "The import address is not allowed.";
pub(crate) const TEAM_INTAKE_REPLACE: &str = "Replace";
pub(crate) fn team_intake_replace(name: &str, id: &str) -> String {
    format!("Replace {name} ({id})?")
}
pub(crate) const TEAM_LOAD_FAILED: &str = "Custom entries could not be loaded.";
pub(crate) const TEAM_LOADING: &str = "Loading custom entries…";
pub(crate) const TEAM_RETRY: &str = "Try again";
pub(crate) const TEAM_BUILT_IN: &str = "Built-in";
pub(crate) const TEAM_CUSTOM: &str = "Custom";
pub(crate) const TEAM_SYSTEM_PROMPT: &str = "System prompt";
pub(crate) const TEAM_SYSTEM_PROMPT_NOTE: &str = "The built-in agent's instructions · read-only";
pub(crate) const TEAM_CUSTOMIZATIONS: &str = "Your customizations";
pub(crate) const TEAM_SHARED_CUSTOMIZATIONS: &str =
    "Added to the end of the installed agent file, so providers sharing that file see it too";
pub(crate) const TEAM_DISCARD: &str = "Discard";
pub(crate) const TEAM_SESSION_NOTE: &str = "New sessions pick it up; running ones keep theirs.";
pub(crate) const TEAM_PROVIDER_UNAVAILABLE: &str = "Not installed for this provider, or no provider is available.";
pub(crate) const TEAM_BUILTIN_FAILED: &str = "Customizations could not be loaded or saved. Try again.";
pub(crate) const TEAM_SAVE: &str = "Save";
pub(crate) const TEAM_MARKDOWN_DELIMITERS: &str = "Frontmatter needs opening and closing delimiters.";
pub(crate) const TEAM_MARKDOWN_YAML: &str = "Frontmatter is not valid YAML with a name and description.";
pub(crate) const TEAM_MARKDOWN_BLANK: &str = "Name and description cannot be blank.";
pub(crate) const TEAM_INTAKE_ID_INVALID: &str = "Enter a valid asset ID.";
pub(crate) const TEAM_INTAKE_URL_INVALID: &str = "Enter a valid URL with an asset ID.";
pub(crate) const TEAM_INTAKE_BUILTIN: &str = "This ID is already a built-in — customize it instead.";
pub(crate) const TEAM_INTAKE_CONFIRM: &str = "Confirm replacement before saving.";
pub(crate) const TEAM_INTAKE_FAILED: &str = "The asset could not be saved.";
pub(crate) const TEAM_EDITOR_FAILED: &str = "The asset could not be loaded or saved. Try again.";
pub(crate) const TEAM_NAME: &str = "Name";
pub(crate) const TEAM_DESCRIPTION: &str = "Description";
pub(crate) const TEAM_JOB_TITLE: &str = "Job title";
pub(crate) const TEAM_ID: &str = "ID";
pub(crate) const TEAM_BODY: &str = "Markdown";
pub(crate) const TEAM_ADD_FILE: &str = "+ Add file";
pub(crate) const TEAM_FILE_PATH: &str = "Relative file path";
pub(crate) const TEAM_FILE_INVALID: &str = "Enter a unique relative path without parent directories.";
pub(crate) const TEAM_FILE_MISSING: &str = "The bundle must contain SKILL.md.";
pub(crate) fn team_provider(provider: &str) -> String {
    format!("For {provider} ▾")
}
pub(crate) fn team_count(label: &str, count: usize) -> String {
    format!("{label} {count}")
}
pub(crate) const ROOM_LOCKED: &str = "This room opens when you earn its Bill 03, or ask Sonya to unlock it.";
pub(crate) const UNLOCK_ALL: &str = "Unlock all";
pub(crate) const UNLOCK_ALL_REQUEST: &str = "Unlock every Workshop room for me.";
pub(crate) const WORKSHOP_LOCKED: &str = "Workshop opens after you earn Bill 02s, Bill 02r and Bill 02c.";
pub(crate) const RESEARCHER_STAGES: &str = "Ask the Phases researcher";
pub(crate) const RESEARCHER_ROUTINES: &str = "Ask the Routines researcher";
pub(crate) const RESEARCHER_PUBLICATION: &str = "Ask the Publication researcher";
pub(crate) const RESEARCHER_CONTEXT: &str = "Ask the Context researcher";
pub(crate) const RESEARCHER_TERRAIN: &str = "Ask the Machines researcher";
pub(crate) const WORKSHOP_RESEARCHER_OFFER: &str = "Ask a Workshop researcher";

// --- shared Workshop loading ---
pub(crate) const FLOOR_LOADING: &str = "Loading Workshop…";
pub(crate) const FLOOR_FAILED: &str = "Workshop could not be loaded.";
pub(crate) fn floor_revision(id: &str, revision: i64) -> String {
    format!("{id} · revision {revision}")
}

// --- flyovers (subtask 18) ---
pub(crate) const FLYOVER_SUGGESTIONS: &str = "Suggested here";
pub(crate) const FLYOVER_START: &str = "Start";
pub(crate) const FLYOVER_DISMISS: &str = "Dismiss";
pub(crate) const FLYOVER_DISMISS_FAILED: &str = "The suggestion could not be dismissed.";
pub(crate) const FLYOVER_SEND_UNAVAILABLE: &str = "The session is unavailable. Your message was not sent.";
pub(crate) const FLYOVER_HARNESS_OWNED: &str = "This session is controlled by the harness. Your message was not sent.";
pub(crate) const FLYOVER_NONE: &str = "Nothing to show.";
pub(crate) const FLYOVER_UNAVAILABLE: &str = "This information is unavailable.";
pub(crate) const FLYOVER_LOADING: &str = "Loading…";
pub(crate) const FLYOVER_PENDING: &str = "Pending";
pub(crate) const FLYOVER_TRIAL_RUNNING: &str = "Running";
pub(crate) const FLYOVER_SUCCEEDED: &str = "Succeeded";
pub(crate) const FLYOVER_FAILED: &str = "Failed";
pub(crate) const FLYOVER_INCONCLUSIVE: &str = "Inconclusive";
pub(crate) const FLYOVER_UNCERTAIN: &str = "Uncertain";

// --- rooms (subtask 17) ---
pub(crate) const ROOM_ACCEPTED: &str = "Accepted work";
pub(crate) const ROOM_TRIALS: &str = "Trials";
pub(crate) const ROOM_NO_WORK: &str = "No accepted work yet.";
pub(crate) const ROOM_NO_TRIALS: &str = "No trials yet.";
pub(crate) const ROOM_ORIGIN: &str = "Originating trial";
pub(crate) const ROOM_OBSERVED: &str = "Observed";
pub(crate) const ROOM_PROJECTED: &str = "Projected";
pub(crate) const ROOM_COMPARISON: &str = "Comparison";
pub(crate) const ROOM_COMPARISON_SUPPORTS: &str = "Supports";
pub(crate) const ROOM_COMPARISON_DOES_NOT_SUPPORT: &str = "Does not support";
pub(crate) const ROOM_PAYLOAD_UNAVAILABLE: &str = "This revision cannot be displayed.";
pub(crate) const ROOM_STAGE_UNNAMED: &str = "Unnamed phase";
pub(crate) const ROOM_GATE_USER: &str = "Gate: user opens";
pub(crate) const ROOM_GATE_QUORUM: &str = "Gate: reviewer quorum";
pub(crate) const ROOM_SCHEDULE: &str = "Schedule";
pub(crate) const ROOM_PROVIDER: &str = "Provider";
pub(crate) const ROOM_DESTINATION: &str = "Destination";
pub(crate) const ROOM_MACHINE: &str = "Machine";
pub(crate) const ROOM_SCOPE_STAGES: &str = "Scope: phases";
pub(crate) const ROOM_SCOPE_ROUTINES: &str = "Scope: routines";
pub(crate) const ROOM_SCOPE_BOTH: &str = "Scope: phases and routines";
pub(crate) const ROOM_EVIDENCE: &str = "Trial evidence";
pub(crate) const ROOM_NO_PUBLISH: &str = "This trial intentionally did not publish.";
pub(crate) const ROOM_CHECK_READINESS: &str = "Check readiness";
pub(crate) const ROOM_READINESS_FAILED: &str = "Readiness could not be checked.";
pub(crate) const ROOM_SATISFIED: &str = "Satisfied";
pub(crate) const ROOM_MISSING: &str = "Missing";
pub(crate) const ROOM_RUN: &str = "Run trial";
pub(crate) const ROOM_ACCEPT_NEW: &str = "Accept as new work";
pub(crate) const ROOM_ACCEPT_REVISION: &str = "Accept as a revision of";
pub(crate) const ROOM_ACTION_FAILED: &str = "The Workshop action failed.";
pub(crate) const ROOM_LINKS: &str = "Project links";
pub(crate) const ROOM_LINKED: &str = "Linked";
pub(crate) const ROOM_COPIED: &str = "Copied";
pub(crate) const ROOM_UNLINK: &str = "Unlink";
pub(crate) const ROOM_SWITCH: &str = "Switch to";
pub(crate) const ROOM_PENDING: &str = "Application pending; unlink and switch are unavailable.";
pub(crate) const ROOM_SELECT_PROJECT: &str = "Choose a project";
pub(crate) const ROOM_CONFIRM: &str = "Confirm";
pub(crate) const ROOM_CANCEL: &str = "Cancel";
pub(crate) const ROOM_LINK: &str = "Link to project";
pub(crate) const ROOM_COPY: &str = "Copy to project";
pub(crate) const ROOM_PATCHES: &str = "Proposed project fixes";
pub(crate) const ROOM_PATCHES_FAILED: &str = "Project fixes could not be loaded.";
pub(crate) const ROOM_PATCH_RATIONALE: &str = "Rationale";
pub(crate) const ROOM_PATCH_DETAILS: &str = "Proposed change";
pub(crate) const ROOM_PATCH_APPROVE: &str = "Approve fix";
pub(crate) const ROOM_PATCH_DISMISS: &str = "Dismiss";
pub(crate) const ROOM_PATCH_FAILED: &str =
    "The fix could not be applied. It may be stale; refresh and review it again.";
pub(crate) fn room_patch_confirmation(project: &str) -> String {
    format!("Apply this fix to {project}?")
}
pub(crate) fn room_confirm_link(project: &str, item: &str, revision: i64, copy: bool) -> String {
    if copy {
        format!("Copy {item}, revision {revision}, to {project}?")
    } else {
        format!("Link {item}, revision {revision}, to {project}?")
    }
}
pub(crate) fn room_pending_revision(revision: i64) -> String {
    format!("Pending revision {revision}")
}

// --- project entries (subtask 21) ---
pub(crate) const PROJECT_ENTRIES: &str = "From your Workshop";
pub(crate) const PROJECT_ADD: &str = "Add from Workshop";
pub(crate) const PROJECT_NO_LINKS: &str = "No linked work.";
pub(crate) const PROJECT_NO_WORK: &str = "No accepted work is available.";
pub(crate) const PROJECT_LOAD_FAILED: &str = "Workshop links could not be loaded.";
pub(crate) const PROJECT_WRITE_FAILED: &str = "The work could not be added. Refresh and try again.";
pub(crate) const PROJECT_LINK: &str = "Link";
pub(crate) const PROJECT_COPY: &str = "Copy";
pub(crate) const PROJECT_CANCEL: &str = "Cancel";
pub(crate) const PROJECT_SELECT_REVISION: &str = "Choose the latest revision";
pub(crate) const PROJECT_APPLIED_UNAVAILABLE: &str = "Applied work could not be read.";
pub(crate) fn project_stage_count(count: usize) -> String {
    format!("Applied phase definitions: {count}")
}
pub(crate) fn project_publication_pin(item: &str, revision: i64) -> String {
    format!("Applied publication: {item} · revision {revision}")
}
pub(crate) fn project_link_status(item: &str, applied: Option<i64>, latest: i64) -> String {
    match applied {
        Some(applied) => format!("{item} · applied revision {applied} · latest revision {latest}"),
        None => format!("{item} · not yet applied · latest revision {latest}"),
    }
}
/// One Team list row's muted metadata line: origin, then the role when known.
pub(crate) fn team_entry_meta(origin: &str, role: Option<&str>) -> String {
    match role {
        Some(role) => format!("{origin} · {role}"),
        None => origin.to_owned(),
    }
}
/// Joins one Workshop room's facts into its single summary line.
pub(crate) fn summary(parts: &[String]) -> String {
    parts.join(" · ")
}
pub(crate) fn project_confirmation(project: &str, item: &str, revision: i64) -> String {
    format!("Add {item}, revision {revision}, to {project}?")
}

// --- refined surfaces (subtask 20) ---
pub(crate) const REFINED_TERRAIN: &str = "Refined Machines";
pub(crate) const REFINED_REACHABILITY: &str = "Reachability unavailable";
pub(crate) const REFINED_ROOT_REMOTE: &str = "Root is not held on this machine";
pub(crate) const REFINED_ROOT_PLAINTEXT: &str = "Root held in plaintext";
pub(crate) const REFINED_ROOT_LOCKED: &str = "Root held, locked";
pub(crate) const REFINED_ROOT_UNLOCKED: &str = "Root held, unlocked";
pub(crate) const REFINED_ROOT_UNAVAILABLE: &str = "Root custody unavailable";
pub(crate) const REFINED_STAGES: &str = "Placed phases";
pub(crate) const REFINED_ACTIVE: &str = "Active execution";
pub(crate) const REFINED_ACTIVE_UNATTRIBUTED: &str = "Active executions without an available machine association";
pub(crate) const REFINED_CREDENTIALS_UNAVAILABLE: &str = "Machine credential custody unavailable";
pub(crate) const REFINED_PROJECT_CREDENTIALS: &str =
    "Project publication credentials (metadata only; machine custody unavailable)";
pub(crate) const REFINED_CREDENTIAL_PRESENT: &str = "Credential present";
pub(crate) const REFINED_CREDENTIAL_MISSING: &str = "Credential missing";
pub(crate) const REFINED_CREDENTIAL_NOT_REQUIRED: &str = "Credential not required";
pub(crate) const REFINED_OPEN_MACHINES: &str = "Open Machines settings";
pub(crate) const OPEN_REFINED_TERRAIN: &str = "Open refined Machines in the Workshop";
pub(crate) fn refined_stage(ticket: &str, stage: u32) -> String {
    format!("{ticket} · phase {stage}")
}

// --- room layouts ---
pub(crate) const ROOM_YOUR_STAGES: &str = "Your phases";
pub(crate) const ROOM_YOUR_ROUTINES: &str = "Your routines";
pub(crate) const ROOM_YOUR_PUBLICATIONS: &str = "Your publications";
pub(crate) const ROOM_YOUR_CONTEXT: &str = "Your context sets";
pub(crate) const ROOM_YOUR_RULES: &str = "Your rules";
pub(crate) const ROOM_PROJECT_PROPOSALS: &str = "Proposed to projects";
pub(crate) const ROOM_NO_PROJECT_PROPOSALS: &str = "No proposals to projects yet.";
pub(crate) const ROOM_ADOPTION: &str = "Project adoption";
pub(crate) const ROOM_PUSHER_PERMISSIONS: &str = "Pusher and permissions";
pub(crate) const ROOM_LAST_JOBS: &str = "Last jobs";
pub(crate) const ROOM_JOBS_UNAVAILABLE: &str = "Job history is not available here.";
pub(crate) const ROOM_NO_JOBS: &str = "No recorded scheduled executions.";
pub(crate) const ROOM_ROUTINE_NOT_ADOPTED: &str = "No applied routine adoption is recorded.";
pub(crate) const ROOM_JOB_ABORTED: &str = "Aborted";
pub(crate) const ROOM_TIMER: &str = "Timer";
pub(crate) const ROOM_GATE_POLICY: &str = "Gate policy";
pub(crate) const ROOM_STAGE_MACHINE_UNAVAILABLE: &str = "Machine placement is not available in this definition.";
pub(crate) const ROOM_PUBLICATION_ACTION: &str = "Action";
pub(crate) const ROOM_PERMISSIONS_UNAVAILABLE: &str = "Pusher permissions are not available in this record.";
pub(crate) const ROOM_PUBLICATION_NOT_LINKED: &str = "Not linked to a project.";
pub(crate) const ROOM_PUBLICATION_NOT_APPLIED: &str = "The publication has not been applied to this project.";
pub(crate) const ROOM_PUBLICATION_GRANTED: &str = "Credential granted to this project";
pub(crate) const ROOM_PUBLICATION_NOT_GRANTED: &str = "Credential not granted to this project";
pub(crate) const ROOM_PUBLICATION_ORIGIN_MATCH: &str = "Credential origin matches";
pub(crate) const ROOM_PUBLICATION_ORIGIN_MISMATCH: &str = "Credential origin does not match";
pub(crate) const ROOM_PUBLICATION_SHARING_UNAVAILABLE: &str = "Sharing is not enabled";
pub(crate) const ROOM_PUBLICATION_CONFIGURATION_ONLY: &str = "Configuration facts do not confirm authentication.";
pub(crate) const ROOM_TERRAIN_MISSING: &str = "Machine not admitted";
pub(crate) const ROOM_TERRAIN_MACHINE_UNKNOWN: &str = "Machine name unavailable";
pub(crate) const ROOM_TERRAIN_MAP: &str = "Machine placement map";
pub(crate) const ROOM_TERRAIN_MAP_KNOWN: &str = "Local and admitted machines";
pub(crate) const ROOM_TERRAIN_LOCAL: &str = "Local machine";
pub(crate) const ROOM_TERRAIN_ADMITTED: &str = "Admitted machine";
pub(crate) const ROOM_TERRAIN_DESTINATIONS_UNAVAILABLE: &str = "Machine-to-destination associations are unavailable.";
pub(crate) const ROOM_TERRAIN_PROJECT_UNAVAILABLE: &str = "Known machines are unavailable without a project.";
pub(crate) const ROOM_TERRAIN_UNAVAILABLE: &str =
    "Reachability, capacity and destinations are not available in this rule.";
pub(crate) const ROOM_FLOW_SEQUENCE: &str = "Sequence";
pub(crate) const ROOM_FLOW_SELECTOR: &str = "Selector";
pub(crate) const ROOM_FLOW_FALLBACK: &str = "Fallback";
pub(crate) const ROOM_FLOW_PARALLEL: &str = "Parallel";
pub(crate) const ROOM_FLOW_ALWAYS: &str = "Continue regardless of outcome";

// --- Stages room ---
pub(crate) const STAGES_LIBRARY_EMPTY: &str =
    "Nothing saved yet. Describe a flow you already use to the phase researcher.";
pub(crate) const STAGES_BRING_TITLE: &str = "Bring a flow you already use";
pub(crate) const STAGES_BRING_BODY: &str = "Tell the phase researcher how you ship today: a CI workflow, Makefile targets, the agents you run, or just a sentence. Name a folder if it lives on disk. You get a draft of phases to adjust and save. No trial needed.";
pub(crate) const STAGES_BRING_HINT: &str =
    "e.g. “plan with me, then build, then run our CI in .github/workflows/ci.yml”";
pub(crate) const STAGES_SEND: &str = "Send";
pub(crate) const STAGES_STATE_LIVE: &str = "Live";
pub(crate) const STAGES_STATE_DRAFT: &str = "Draft";
pub(crate) const STAGES_STATE_DRAFTING: &str = "Drafting";
pub(crate) const STAGES_STATE_ARCHIVED: &str = "Archived";
pub(crate) const STAGES_SELECT: &str = "Choose a phase set to view it.";
pub(crate) const STAGES_FLOW_NOTE: &str = "The steps this phase runs.";
pub(crate) const STAGES_GATE: &str = "Gate";
pub(crate) const STAGES_GATE_NOTE: &str = "Decides whether the ticket moves on after this phase's flow.";
pub(crate) const STAGES_WORKSPACE: &str = "Workspace";
pub(crate) const STAGES_WORKSPACE_NOTE: &str = "Where this phase's flow runs.";
pub(crate) const STAGES_WORKSPACE_AGENT: &str = "Agent workspace";
pub(crate) const STAGES_WORKSPACE_USER: &str = "User workspace";
pub(crate) const STAGES_NO_POLICIES: &str = "No reviewer quorum policies yet.";
pub(crate) const STAGES_ARROW: &str = "→";
pub(crate) const STAGES_CONTINUES: &str = "Continues on failure";
pub(crate) fn node_kind_name(kind: &str) -> &'static str {
    match kind {
        "AgentNode" => "Agent",
        "ScriptNode" => "Script",
        "ShellNode" => "Shell command",
        "MessageNode" => "Message",
        "PermissionNode" => "Permission request",
        "YachInteractiveSession" => "Interactive session",
        "GitHttpsPush" => "Git push",
        "YachShare" => "Yach share",
        _ => "Step",
    }
}
/// The selected phase's card title: its number and name.
pub(crate) fn stage_card_title(number: usize, name: &str) -> String {
    format!("Phase {number} · {name}")
}
pub(crate) const STAGES_CONFIGURE: &str = "Configure this phase";
pub(crate) const STAGES_AGENT: &str = "Agent";
pub(crate) const LIST_SEPARATOR: &str = ", ";
pub(crate) const STAGES_AGENT_NOTE: &str = "Who this phase's interactive session runs as by default.";
pub(crate) const STAGES_AGENTS_UNAVAILABLE: &str = "Installed providers and agents could not be read.";
/// A provider's own default agent, as an interactive session choice.
pub(crate) fn session_provider_default(provider: &str) -> String {
    format!("{provider} default")
}
/// An installed agent on a provider, as an interactive session choice.
pub(crate) fn session_agent(agent: &str, provider: &str) -> String {
    format!("{agent} · {provider}")
}
pub(crate) const META_DOT: &str = "·";
pub(crate) const STAGES_SEND_EMPTY: &str = "Describe the flow first.";
pub(crate) const STAGES_EXPLAIN: &str =
    "A phase is a flow that does the work, then the gate that decides whether the ticket moves on.";
pub(crate) const STAGES_DRAFTING: &str = "Drafting…";
pub(crate) const STAGES_DRAFTING_NOTE: &str = "The phase researcher is drafting. Phases appear here as it goes.";
pub(crate) const STAGES_DRAFT_READY: &str = "Draft ready";
pub(crate) const STAGES_SHAPE: &str = "Shape";
pub(crate) const STAGES_GATE_USER: &str = "You open it";
pub(crate) const STAGES_GATE_QUORUM: &str = "Reviewer quorum";
pub(crate) const STAGES_MOVE_LEFT: &str = "Move left";
pub(crate) const STAGES_MOVE_RIGHT: &str = "Move right";
pub(crate) const STAGES_REMOVE: &str = "Remove";
pub(crate) const STAGES_SAVE: &str = "Save";
pub(crate) const STAGES_DISMISS: &str = "Dismiss draft";
pub(crate) const STAGES_MOVE_TO_DRAFTS: &str = "Move to drafts";
pub(crate) const STAGES_ARCHIVE: &str = "Archive";
pub(crate) const STAGES_RESTORE: &str = "Restore";
pub(crate) const STAGES_CANCEL: &str = "Cancel";
pub(crate) const STAGES_SAVING: &str = "Saving…";
pub(crate) const STAGES_SAVE_FAILED: &str = "Could not save the phase set. Try again.";
pub(crate) const STAGES_NOT_LINKED: &str = "Not linked";
pub(crate) const STAGES_CHAT_OPENING: &str = "Connecting to the phase researcher…";
pub(crate) const STAGES_RUN: &str = "Run trial";
pub(crate) const STAGES_ACCEPT: &str = "Accept";

// --- Tasks configuration ---
pub(crate) const TASKS: &str = "Tasks";
pub(crate) const TASK_LISTS: &str = "Task lists";
pub(crate) const TASK_SCHEMAS: &str = "Task schemas";
pub(crate) const TASK_NEW_LIST: &str = "New list";
pub(crate) const TASK_NEW_SCHEMA: &str = "New schema";
pub(crate) const TASK_NO_LISTS: &str = "No task lists yet.";
pub(crate) const TASK_NO_SCHEMAS: &str = "No schemas yet.";
pub(crate) const TASK_NO_ENTRIES: &str = "No entries yet.";
pub(crate) const TASK_NO_FIELDS: &str = "No fields yet.";
pub(crate) const TASK_FIELDS: &str = "Fields";
pub(crate) const TASK_SELECT_LIST: &str = "Choose a task list, or start a new one.";
pub(crate) const TASK_SELECT_SCHEMA: &str = "Choose a task schema, or start a new one.";
pub(crate) const TASK_SELECT_ENTRY: &str = "Choose an entry to edit it.";
pub(crate) fn task_list_meta(entries: usize, schema: Option<&str>) -> String {
    let entries = if entries == 1 {
        "1 entry".to_owned()
    } else {
        format!("{entries} entries")
    };
    match schema {
        Some(schema) => format!("{entries} · {schema}"),
        None => entries,
    }
}
pub(crate) fn task_schema_meta(fields: usize) -> String {
    if fields == 1 {
        "1 field".to_owned()
    } else {
        format!("{fields} fields")
    }
}
pub(crate) const TASK_REQUIRED: &str = "Required";
pub(crate) const TASK_TYPE_TEXT: &str = "Text";
pub(crate) const TASK_TYPE_AGENT: &str = "Agent";
pub(crate) const TASK_TYPE_FILE_LIST: &str = "File list";
pub(crate) const TASK_TYPE_WORKBOOKS: &str = "Workbooks";
pub(crate) const TASK_ADD_FIELD: &str = "Add field";
pub(crate) const TASK_FIELD_NAME_PLACEHOLDER: &str = "Field name";
pub(crate) const TASK_SCHEMA_NAME_PLACEHOLDER: &str = "Schema name";
pub(crate) const TASK_ATTACH_TO_PROJECTS: &str = "Attach to projects";
pub(crate) const TASK_REMOVE_FIELD: &str = "Remove field";
pub(crate) const TASK_SCHEMA: &str = "Schema";
pub(crate) const TASK_ENTRIES: &str = "Entries";
pub(crate) const TASK_ADD_ENTRY: &str = "Add entry";
pub(crate) const TASK_TITLE: &str = "Title";
pub(crate) const TASK_DEPENDS_ON: &str = "Depends on";
pub(crate) const TASK_REMOVE_ENTRY: &str = "Remove entry";
pub(crate) const TASK_ENTRY_TITLE_PLACEHOLDER: &str = "Entry title";
pub(crate) const TASK_LOAD_FAILED: &str = "Tasks could not be loaded.";
pub(crate) const TASK_SCHEMA_SAVE_FAILED: &str = "Could not save the schema. Try again.";
pub(crate) const TASK_LIST_SAVE_FAILED: &str = "Could not save the list. Try again.";
pub(crate) const PHASE_TASKS_NONE: &str = "None";
pub(crate) const PHASE_TASKS_DYNAMIC: &str = "Dynamic";
pub(crate) const PHASE_TASKS_AFFIXED: &str = "Affixed";
pub(crate) const PHASE_TASKS_HYBRID: &str = "Hybrid";
pub(crate) const PHASE_TASKS_DYNAMIC_SCHEMA: &str = "Dynamic schema";
pub(crate) const PHASE_TASKS_AFFIXED_LIST: &str = "Affixed task list";
pub(crate) const PHASE_TASKS_NOTE: &str = "How this phase tracks its work as tasks.";
pub(crate) fn task_schema_used_by(list_names: &str) -> String {
    format!("Also uses {list_names}")
}
pub(crate) fn phase_tasks_uses_schema(schema: &str) -> String {
    format!("Uses {schema} schema")
}
/// A phase's caption in the phase map: its number and how its gate opens.
pub(crate) fn stage_number(number: usize, gate: &str) -> String {
    format!("Phase {number} · {gate}")
}
/// A quorum policy option in the gate picker.
pub(crate) fn stage_quorum_policy(policy_id: &str) -> String {
    format!("Quorum · {policy_id}")
}
/// A library row's summary: stage count and where it is linked.
pub(crate) fn stage_set_summary(stages: usize, projects: &[String]) -> String {
    let count = if stages == 1 {
        "1 phase".to_owned()
    } else {
        format!("{stages} phases")
    };
    if projects.is_empty() {
        format!("{count} · {STAGES_NOT_LINKED}")
    } else {
        format!("{count} · {}", projects.join(", "))
    }
}
/// A shape option: the shape's name and its stage count.
pub(crate) fn stage_shape(stages: usize) -> String {
    if stages == 1 {
        "1 phase".to_owned()
    } else {
        format!("{stages} phases")
    }
}
/// A saved set's revision line.
pub(crate) fn stage_set_revision(revision: i64, projects: &[String]) -> String {
    if projects.is_empty() {
        format!("Revision {revision} · {STAGES_NOT_LINKED}")
    } else {
        format!("Revision {revision} · linked to {}", projects.join(", "))
    }
}

pub(crate) const TEAM_RESPONSE_SAVED: &str = "Saved";
pub(crate) const TEAM_RESPONSE_DISCARD: &str = "Discard";
pub(crate) fn team_response_source(title: &str) -> String {
    format!("Saved from chat in “{title}”")
}

pub(crate) const TEAM_CUSTOMIZED: &str = "customized";

pub(crate) const TEAM_RESPONSE_SAVED_FROM_CHAT: &str = "Saved from chat";
pub(crate) const TEAM_RESPONSE_YOURS: &str = "Yours";
/// Words a satisfied Workshop prerequisite for display.
pub fn readiness_check(check: &hades::workshop::ReadinessCheck) -> &'static str {
    use hades::workshop::ReadinessCheck;
    match check {
        ReadinessCheck::Definition => "Flow definition is present",
        ReadinessCheck::Schedule => "Schedule is valid",
        ReadinessCheck::PublicationSettings => "Publication settings are valid",
        ReadinessCheck::Machine => "Machine is admitted",
        ReadinessCheck::Baseline => "Baseline execution is available",
    }
}

/// Words an unavailable Workshop prerequisite for display.
pub fn missing_input(input: &hades::workshop::MissingInput) -> &'static str {
    use hades::workshop::MissingInput;
    match input {
        MissingInput::Definition => "Flow definition is empty",
        MissingInput::Schedule => "Schedule is invalid",
        MissingInput::PublicationSettings { .. } => "Publication settings are invalid or unavailable",
        MissingInput::Machine => "Machine is not admitted or is unavailable",
        MissingInput::BaselineUnavailable => {
            "Baseline is unavailable. A fresh baseline and candidate may be run under comparable inputs."
        }
    }
}

const INVALID_BUILD: &str = "The build definition is invalid and could not be applied to the project";

/// Words a persisted link application failure.
pub fn apply_failure_reason(reason: &hades::workshop::ApplyFailureReason) -> &str {
    use hades::workshop::ApplyFailureReason as Reason;
    match reason {
        Reason::InvalidTerrain | Reason::InvalidPublication | Reason::InvalidTask => "Workshop input is invalid",
        Reason::NoLibraryWork => "This room keeps no library work",
        Reason::InvalidBuild => INVALID_BUILD,
        Reason::InvalidStage => "The phase definition is invalid",
        Reason::InvalidGate => "The selected gate policy is unavailable for this project",
        Reason::PermissionReadFailed => "Project permission sets could not be read",
        Reason::UnknownPermissionSet => "A selected permission set is unavailable for this project",
        Reason::TaskEligibilityReadFailed => "Workshop response could not be received",
        Reason::TaskSchemasUnattached => "This phase set's task schemas are not attached to this project",
        Reason::MachineNotAdmitted => "Machine is not admitted or is unavailable",
        Reason::PublicationNameTaken => "A publication profile with this name already exists",
        Reason::PublicationUnavailable => "The publication profile could not be applied",
        Reason::TaskUnavailable => "Routine unavailable",
        Reason::RevisionNotApplied => "Revision not applied",
        Reason::TaskNotOwnerLocal => "Routine is not owned by this machine",
        Reason::TaskHandoffInProgress => "Routine handoff is in progress",
        Reason::Legacy(text) => text,
    }
}

/// Words a publication trial baseline result.
pub fn publication_baseline(baseline: &hades::workshop::PublicationBaseline) -> &'static str {
    match baseline {
        hades::workshop::PublicationBaseline::NoRetainedPublications => {
            "No retained publications are available for the baseline. A fresh baseline is needed."
        }
    }
}

/// Words a Workshop researcher's identity.
pub fn researcher_name(researcher: hades::user::Researcher) -> &'static str {
    match researcher {
        hades::user::Researcher::Phases => PHASE_RESEARCHER_NAME,
        hades::user::Researcher::Context => CONTEXT_RESEARCHER_NAME,
        hades::user::Researcher::Machines => MACHINES_RESEARCHER_NAME,
    }
}

pub(crate) const WORKBOOK_PREVIEW: &str = "Entry preview";
pub(crate) const WORKBOOK_RAIL_BUTTON: &str = "Workbooks";
pub(crate) const WORKBOOK_RAIL_TITLE: &str = "Workbooks";
pub(crate) const WORKBOOK_RAIL_LOADED: &str = "Loaded by this phase";
pub(crate) const WORKBOOK_RAIL_ALSO: &str = "Also in this project · not loaded";
pub(crate) const WORKBOOK_RAIL_NONE: &str = "No workbook for this phase.";
pub(crate) const WORKBOOK_RAIL_CHOOSE: &str = "Choose one in Workshop → Phases";
pub(crate) const WORKBOOK_RAIL_UNAVAILABLE: &str = "The workbook can't be read.";
pub(crate) const WORKBOOK_RAIL_LOADING: &str = "Reading the workbook…";
pub(crate) const WORKBOOK_NOT_WRITTEN: &str = "Not written yet";
pub(crate) const WORKBOOK_RAIL_GLOBALS: &str = "Global workbooks";
pub(crate) const WORKBOOK_RAIL_NAMED: &str = "Named by this phase's tasks";
pub(crate) const WORKBOOK_RAIL_DOCS: &str = "Docs";
pub(crate) const WORKBOOK_RAIL_EXEMPLARS: &str = "Exemplars";
pub(crate) const WORKBOOK_RAIL_MISSING: &str = "missing";
pub(crate) const WORKBOOK_RAIL_FILE_LOADING: &str = "Reading the file…";
pub(crate) const WORKBOOK_RAIL_FILE_UNAVAILABLE: &str = "This file can't be read.";
/// A workbook's size as the agent sees it, e.g. "~11k tokens".
pub(crate) fn workbook_tokens(tokens: usize) -> String {
    match tokens {
        n if n >= 1_000_000 => format!("~{}.{}M tokens", n / 1_000_000, n % 1_000_000 / 100_000),
        n if n >= 10_000 => format!("~{}k tokens", n / 1000),
        n if n >= 1_000 => format!("~{}.{}k tokens", n / 1000, n % 1000 / 100),
        n => format!("~{n} tokens"),
    }
}
/// A file group heading with its count, e.g. "Docs 3".
pub(crate) fn workbook_file_group(label: &str, count: usize) -> String {
    format!("{label} {count}")
}
pub(crate) const WORKBOOK_PHASE: &str = "Ticket workbook";
pub(crate) const WORKBOOK_PHASE_GLOBALS: &str = "Global workbooks";
pub(crate) const WORKBOOK_PHASE_GLOBALS_NONE: &str = "None";
pub(crate) const WORKBOOK_PHASE_GLOBALS_NOTE: &str =
    "Every task of this phase brings these workbooks' docs and exemplars with it.";
pub(crate) const WORKBOOK_PHASE_GLOBALS_EMPTY: &str = "No global workbooks yet. Make them in Phases → Workbooks.";
pub(crate) const WORKBOOK_TASKLESS: &str = "Reaches agents only through this phase's tasks.";
pub(crate) const WORKBOOK_PHASE_NONE: &str = "No workbook";
pub(crate) const WORKBOOK_WRITES: &str = "Writes";
pub(crate) const WORKBOOK_READS: &str = "Reads";
pub(crate) const WORKBOOK_HIDDEN: &str = "Not shown";
pub(crate) fn workbook_phase_summary(name: &str, writes: usize, reads: usize) -> String {
    format!("{name} · writes {writes} · reads {reads}")
}
pub(crate) const REVIEW_SCHEMAS: &str = "Review schemas";

pub(crate) fn review_field_kind(kind: hades::reviews::ReviewFieldKind) -> &'static str {
    use hades::reviews::ReviewFieldKind;
    match kind {
        ReviewFieldKind::Text => "Text",
        ReviewFieldKind::Severity => "Severity",
        ReviewFieldKind::Locations => "Locations",
        ReviewFieldKind::Reviewer => "Reviewer",
    }
}
pub(crate) const STAGES_NO_REVIEW_SCHEMA: &str = "No default review schema";
pub(crate) const STAGES_REVIEW_SCHEMA_NOTE: &str = "New reviews in this phase use this schema unless another is selected.";
pub(crate) const NEW_REVIEW_SCHEMA: &str = "New review schema";
pub(crate) const REVIEW_SCHEMA_NAME: &str = "Review schema name";
pub(crate) const REVIEW_SCHEMA_ALLOW_PARENT: &str = "Can defer to a parent review";
pub(crate) const REVIEW_SELECT_SCHEMA: &str = "Choose a review schema, or start a new one.";
pub(crate) const REVIEW_SCHEMAS_EMPTY: &str = "No review schemas yet.";
pub(crate) const REVIEW_SCHEMAS_LOADING: &str = "Loading review schemas…";
pub(crate) const REVIEW_SCHEMAS_FAILED: &str = "Review schemas could not be loaded.";
pub(crate) const REVIEW_TASK_SCHEMA: &str = "Remediation Task schema";
pub(crate) const REVIEW_NO_TASK_SCHEMA: &str = "No Task schema";
pub(crate) const REVIEW_SCHEMA_REMOVE_FIELD: &str = "Remove field";
