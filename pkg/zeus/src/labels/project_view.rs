pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const OPEN_FLYOVER: &str = "Open project overview";
pub(crate) const YACH: &str = "Yach";
pub(crate) const USER_LOAD_FAILED: &str = "Could not load your unlocked views.";
pub(crate) const JUST_DO_IT: &str = "Just do it";
pub(crate) const NEW_TICKET: &str = "New ticket";
pub(crate) const NEW_TICKET_TITLE: &str = "Title";
pub(crate) const NEW_TICKET_TITLE_HINT: &str = "What is this ticket for?";
pub(crate) const NEW_TICKET_WORK: &str = "Work to do (optional)";
pub(crate) const NEW_TICKET_FLOWS: &str = "Phase set";
pub(crate) const NEW_TICKET_RETRY: &str = "Try again";
pub(crate) const NEW_TICKET_OPEN_WORKSHOP: &str = "Open the Workshop";
pub(crate) const NEW_TICKET_FLOWS_EMPTY_HINT: &str =
    "Bring a flow you already use in the Workshop's Phases room and link it here, then come back.";
pub(crate) const NEW_TICKET_FLOWS_LOADING: &str = "Loading linked phase sets…";
pub(crate) const NEW_TICKET_FLOWS_FAILED: &str = "Could not load this project's linked phase sets.";
pub(crate) const NEW_TICKET_FLOWS_EMPTY: &str = "This project has no linked phase sets yet.";
pub(crate) const NEW_TICKET_CREATE: &str = "Create";
pub(crate) const NEW_TICKET_CANCEL: &str = "Cancel";
pub(crate) const NEW_TICKET_CREATING: &str = "Creating the ticket…";
pub(crate) const NEW_TICKET_TITLE_REQUIRED: &str = "Give the ticket a title.";
pub(crate) const NEW_TICKET_STAGE_REQUIRED: &str = "Choose a phase set.";
pub(crate) const UNNAMED_FLOW: &str = "Unnamed flow";
pub(crate) const ABOUT: &str = "About";
pub(crate) const CHANGES: &str = "Work";
pub(crate) const FILES: &str = "Files";
pub(crate) const PROJECT_SHARING: &str = "Project sharing";
pub(crate) const BUILD_TARGETS: &str = "Build targets";
pub(crate) const BUILD_TARGETS_NOTE: &str =
    "The machine allowlist applies to project agents, not to your own build choices.";
pub(crate) const BUILD_ALLOWED_MACHINES: &str = "Machines available to agents";
pub(crate) const BUILD_TARGETS_LOAD_FAILED: &str = "Build targets could not be loaded.";
pub(crate) const CHANGE_MAP: &str = "Change map";
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const MANAGE: &str = "Manage";
pub(crate) const OPEN_MANAGE_COMMAND: &str = "Open project Manage";
pub(crate) const MANAGE_LOADING: &str = "Connecting to Sonya…";
pub(crate) const MANAGE_FAILED: &str = "Could not connect to Sonya. Try again.";
pub(crate) const MANAGE_RETRY: &str = "Retry";
pub(crate) const MANAGE_PROVIDER_REQUIRED: &str = "Choose a harness to talk to Sonya.";
pub(crate) const TICKETS: &str = "Tickets";
pub(crate) const LOADING: &str = "Loading project…";
pub(crate) const LOADING_TICKETS: &str = "Loading tickets…";
pub(crate) const LOADING_ROUTINES: &str = "Loading routines…";
pub(crate) const LOADING_CHANGE_MAP: &str = "Loading the change map…";
pub(crate) const CHANGE_MAP_UNAVAILABLE: &str = "The project's history can't be read.";
pub(crate) const CHANGE_MAP_CHOOSE_BASE: &str = "Choose a base branch";
pub(crate) const CHANGE_MAP_DEFAULT_BASE: &str = "Repository default";
pub(crate) const CHANGE_MAP_NO_BASE: &str = "No comparison base. Choose a branch.";
pub(crate) const CHANGE_MAP_EMPTY: &str = "No commits yet.";
pub(crate) const CHECKED_OUT: &str = "checked out";
pub(crate) const COMMIT_AUTHOR: &str = "Author";
pub(crate) const COMMIT_TIME: &str = "Time";
pub(crate) const COMMIT_BRANCHES: &str = "Branches";

pub(crate) const BRANCHES: &str = "Branches";
pub(crate) const BRANCH_BASE: &str = "base";
pub(crate) const BRANCH_CHECK_OUT: &str = "Check out";
pub(crate) const BRANCH_COMPARE: &str = "Compare with base";
pub(crate) const BRANCH_COPY: &str = "Copy name";
pub(crate) const BRANCH_DELETE: &str = "Delete";
pub(crate) const BRANCH_DELETE_ITEM: &str = "Delete branch…";
pub(crate) const BRANCH_NEW_ITEM: &str = "New branch from here…";
pub(crate) const BRANCH_NEW_HINT: &str = "Branch name";
pub(crate) const BRANCH_CREATE: &str = "Create and check out";
pub(crate) const BRANCH_MORE: &str = "More branch actions";
pub(crate) const BRANCH_CANCEL: &str = "Cancel";
pub(crate) const BRANCH_OK: &str = "OK";
pub(crate) const BRANCH_DIRTY_BODY: &str =
    "The project folder has uncommitted changes. Commit or stash them first; Yach won't move or discard them.";
pub(crate) const BRANCH_DELETE_NOTE: &str =
    "Yach only deletes the branch in this project folder. It never pushes the deletion to the forge.";
pub(crate) const BRANCH_ACTION_FAILED: &str = "The branch action couldn't be completed.";

/// The base the change map counts ahead and behind against, and how many branches the workspace holds,
/// e.g. "Base: main · 2 branches".
pub(crate) fn change_map_following(branch: Option<&str>, branches: usize) -> String {
    let base = branch.map_or_else(|| CHANGE_MAP_CHOOSE_BASE.to_owned(), |branch| format!("Base: {branch}"));
    match branches {
        1 => format!("{base} · 1 branch"),
        count => format!("{base} · {count} branches"),
    }
}

/// How far a branch is from the base, e.g. "3 ahead · 1 behind main".
pub(crate) fn branch_distance(ahead: usize, behind: usize, base: &str) -> String {
    format!("{ahead} ahead · {behind} behind {base}")
}

/// A branch whose commits are all on the base, e.g. "merged into main".
pub(crate) fn branch_merged(base: &str) -> String {
    format!("merged into {base}")
}

/// The checked-out branch's uncommitted-changes note.
pub(crate) fn branch_dirty_line(files: usize) -> String {
    match files {
        1 => "1 uncommitted change".to_owned(),
        count => format!("{count} uncommitted changes"),
    }
}

/// "Check out feat/x?"
pub(crate) fn branch_check_out_title(branch: &str) -> String {
    format!("Check out {branch}?")
}

/// "New branch from main"
pub(crate) fn branch_new_title(from: &str) -> String {
    format!("New branch from {from}")
}

/// "Delete feat/x?"
pub(crate) fn branch_delete_title(branch: &str) -> String {
    format!("Delete {branch}?")
}

/// The delete confirmation's body, naming how many commits are not on the base and listing them.
pub(crate) fn branch_delete_body(ahead: usize, base: &str, commits: &[(String, String)]) -> String {
    let mut body = match ahead {
        0 => format!("Every commit on this branch is already on {base}. Deleting it removes only the branch name."),
        1 => format!(
            "This branch has 1 commit that isn't on {base}. Deleting it removes the branch name; the commit stays in the repository until git cleans it up."
        ),
        count => format!(
            "This branch has {count} commits that aren't on {base}. Deleting it removes the branch name; the commits stay in the repository until git cleans them up."
        ),
    };
    for (summary, id) in commits {
        body.push_str(&format!("\n  {summary}  {id}"));
    }
    body.push_str("\n\n");
    body.push_str(BRANCH_DELETE_NOTE);
    body
}

/// When a commit was made, relative to now, e.g. "2 hours ago".
pub(crate) fn commit_time(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|at| chrono_humanize::HumanTime::from(at - chrono::Utc::now()).to_string())
        .unwrap_or_default()
}
/// Names the tab or section of a project page that is still loading.
pub(crate) fn loading(what: &str) -> String {
    format!("Loading {what}…")
}
pub(crate) const BUILDS_LOADING: &str = "Loading phase sets and builds…";
pub(crate) const BUILDS_FAILED: &str = "Could not load phase sets, builds, and permissions.";
pub(crate) const BUILDS_EMPTY: &str = "No builds are available to this project.";
pub(crate) const BUILD_SETS_EMPTY: &str = "No phase sets are linked to this project.";
pub(crate) const BUILD_SAVE_FAILED: &str = "Could not save build permission.";
pub(crate) const FAILED: &str = "Could not load this project and its tickets.";
pub(crate) const EMPTY: &str = "No tickets yet.";
pub(crate) const STEER: &str = "Ask Sonya…";
pub(crate) const SONYA_SEND: &str = "Send";
pub(crate) const SONYA_SEND_FAILED: &str = "Could not send to Sonya. Your draft is still here.";
pub(crate) const REORDER: &str = "Reorder ticket";
pub(crate) const FILTER_ALL: &str = "All";
pub(crate) const FILTER_NEEDS_ME: &str = "Needs me";
pub(crate) const FILTER_RUNNING: &str = "Running";
pub(crate) const FILTER_LANDED: &str = "Closed";
pub(crate) const ROUTINES: &str = "Routines";
pub(crate) const NEW_ROUTINE: &str = "New routine";
pub(crate) const NEW_ROUTINE_FLOW: &str = "Choose a flow";
pub(crate) const NEW_ROUTINE_LOADING: &str = "Loading flows…";
pub(crate) const NEW_ROUTINE_FLOW_FAILED: &str = "Could not load flows.";
pub(crate) const NEW_ROUTINE_NO_FLOWS: &str = "No flows are available.";
pub(crate) const NEW_ROUTINE_SCHEDULE: &str = "Schedule (cron)";
pub(crate) const NEW_ROUTINE_TRIGGER: &str = "Trigger";
pub(crate) const NEW_ROUTINE_SCHEDULE_CHOICE: &str = "Schedule";
pub(crate) const NEW_ROUTINE_BROADCAST: &str = "Bus broadcast";
pub(crate) const NEW_ROUTINE_WEBHOOK: &str = "Webhook";
pub(crate) const NEW_ROUTINE_MESSAGE: &str = "Tyto message";
pub(crate) const NEW_ROUTINE_RECEIVER: &str = "Receiving machine";
pub(crate) const NEW_ROUTINE_THIS_MACHINE: &str = "This machine";
pub(crate) const NEW_ROUTINE_SOURCE: &str = "Source or connection";
pub(crate) const NEW_ROUTINE_SOURCES_LOADING: &str = "Loading sources…";
pub(crate) const NEW_ROUTINE_SOURCES_UNAVAILABLE: &str = "Sources unavailable.";
pub(crate) const NEW_ROUTINE_SOURCES_EMPTY: &str = "No sources available.";
pub(crate) const NEW_ROUTINE_SOURCE_UNAVAILABLE: &str = "Unavailable";
pub(crate) const NEW_ROUTINE_SENDERS: &str = "Allowed senders (comma separated)";
pub(crate) const NEW_ROUTINE_CHANNELS: &str = "Channels (comma separated; leave blank for all)";
pub(crate) fn routine_source_unavailable(name: &str) -> String {
    format!("{name} · {NEW_ROUTINE_SOURCE_UNAVAILABLE}")
}
pub(crate) fn routine_source_name(name: &str, id: &str) -> String {
    format!("{name} · {id}")
}
pub(crate) const NEW_ROUTINE_DOMAIN: &str = "Domain";
pub(crate) const NEW_ROUTINE_VARIANT: &str = "Variant";
pub(crate) const NEW_ROUTINE_CREATE: &str = "Create routine";
pub(crate) const NEW_ROUTINE_FAILED: &str = "Could not create the routine. Check the trigger and try again.";
pub(crate) const FLYOVER_READINESS: &str = "Readiness";
pub(crate) const FLYOVER_CHANGES: &str = "Changes";
pub(crate) const FLYOVER_ACTORS: &str = "Actors";
/// The project panel's section for the project folder: its checked-out branch and this machine.
pub(crate) const THIS_FOLDER: &str = "This folder";
pub(crate) const CLOSE_PROJECT_FLYOVER: &str = "Close project overview";
pub(crate) const NO_MATCHES: &str = "No matching tickets.";
pub(crate) const NO_ROUTINES: &str = "No routines yet.";
pub(crate) const NO_MATCHING_ROUTINES: &str = "No matching routines.";
pub(crate) const ROUTINES_FAILED: &str = "Could not load routines.";
pub(crate) const CANVAS_FAILED: &str = "Could not load this project layout or its data.";
pub(crate) const TASK_SUCCEEDED: &str = "Succeeded";
pub(crate) const TASK_FAILED: &str = "Failed";
pub(crate) const TASK_ABORTED: &str = "Aborted";
pub(crate) const TASK_NO_RESULT: &str = "No runs yet";
pub(crate) const SETUP_COMMAND: &str = "Workspace setup";
pub(crate) const SETUP_LOADING: &str = "Loading workspace setup…";
pub(crate) const SETUP_EMPTY: &str =
    "No setup commands. Add `takeoff` and `landing` lists to .config/yach.toml or .config/yach.local.toml.";
pub(crate) const SETUP_PROJECT_FILE: &str = ".config/yach.toml";
pub(crate) const SETUP_PERSONAL_FILE: &str = ".config/yach.local.toml";
pub(crate) const SETUP_TAKEOFF: &str = "Takeoff";
pub(crate) const SETUP_BACKGROUND: &str = "Background";
pub(crate) const SETUP_LANDING: &str = "Landing";
pub(crate) const SETUP_APPROVED: &str = "Approved";
pub(crate) const SETUP_APPROVE: &str = "Approve";
pub(crate) const SETUP_LOAD_FAILED: &str = "Could not load workspace setup. Try again.";
pub(crate) const SETUP_APPROVE_FAILED: &str = "Could not approve the command. Try again.";
pub(crate) const SETUP_RETRY: &str = "Try again";
pub(crate) const SETUP_CLOSE: &str = "Close";
pub(crate) const SETUP_CANCEL: &str = "Cancel";
pub(crate) const SETUP_APPROVAL_TITLE: &str = "Approve workspace setup";
pub(crate) const SETUP_APPROVAL_NOTE: &str =
    "This phase runs these commands from the project's setup files. Approve them to launch it.";
pub(crate) const SETUP_APPROVE_AND_LAUNCH: &str = "Approve and launch";
pub(crate) const SETUP_LAUNCH_FAILED: &str = "Approved, but the phase could not launch. See the ticket.";
pub(crate) const SETUP_APPROVE_SETUP: &str = "Approve setup";
pub(crate) fn setup_origin(file: &str, hook: &str) -> String {
    [file, " · ", hook].concat()
}
pub(crate) const CERTIFICATION_UNAVAILABLE: &str = "Machine certification: not reported.";
pub(crate) const CERTIFIED: &str = "Machine key: certified.";
pub(crate) const NOT_CERTIFIED: &str = "Machine key: not certified for this user.";
pub(crate) const STAGE_PLACEMENT: &str = "Where it runs";
pub(crate) const RUNS_ON_LOCAL_DEFAULT: &str = "Runs on this machine.";

pub(crate) fn key_hex(key: &[u8; 32]) -> String {
    key.iter().map(|byte| format!("{byte:02x}")).collect()
}
pub(crate) const STAGES_UNAVAILABLE: &str = "Where this flow runs is unavailable.";
pub(crate) const DELEGATION_PREPARED: &str = "Remote flow: prepared.";
pub(crate) const DELEGATION_START_ATTEMPTED: &str = "Remote flow: start requested.";
pub(crate) const DELEGATION_FAILED: &str = "Remote flow: failed.";
pub(crate) const DELEGATION_RUNNING: &str = "Remote flow: running.";
pub(crate) const DELEGATION_FINISHED: &str = "Remote flow: finished.";
pub(crate) const DELEGATION_LANDED: &str = "Remote flow: landed.";
pub(crate) const DELEGATION_UNKNOWN: &str = "Remote flow: status unavailable.";

pub(crate) fn runs_on_here(name: &str) -> String {
    format!("Runs on {name} (this machine).")
}

pub(crate) fn runs_on(key: &str) -> String {
    format!("Runs on {key}.")
}

pub(crate) const RECORDS_COMMAND: &str = "Ticket archives";
pub(crate) const BUILD_ACCESS: &str = "Build access";
pub(crate) const RECORDS_LOADING: &str = "Loading execution records…";
pub(crate) const RECORDS_EMPTY: &str = "No execution records found.";
pub(crate) const RECORDS_UNAVAILABLE_PEER: &str = "Records unavailable from machine:";
pub(crate) const RECORDS_TRUNCATED: &str = "Some remote records are not shown because the listing reached its limit.";
pub(crate) const RECORDS_REMOTE_MACHINE: &str = "Machine:";
pub(crate) const RECORDS_FAILED: &str = "Execution records could not be loaded.";
pub(crate) const RECORDS_LIST: &str = "Back to records";
pub(crate) const RECORDS_ACCEPTED: &str = "Accepted";
pub(crate) const RECORDS_DISCARDED: &str = "Discarded";
pub(crate) const RECORDS_UNDECIDED: &str = "Landing not decided";
pub(crate) const RECORDS_INCOMPLETE: &str = "Landing incomplete";
pub(crate) const RECORDS_EXPIRED: &str = "Expired";
pub(crate) const RECORDS_OPENING: &str = "Opening record…";
pub(crate) const RECORDS_OPEN_FAILED: &str = "This record could not be opened.";
pub(crate) const RECORDS_READ_ONLY: &str = "Execution record · read only";
pub(crate) const RECORDS_RAW_OLDER: &str = "Raw record: this version did not capture a ticket shape.";
pub(crate) const RECORDS_RAW_INCOMPLETE: &str =
    "Raw record: the captured ticket shape or canvas data is unavailable or invalid.";
pub(crate) const RECORDS_GATE_UNAVAILABLE: &str = "Gate decision history not captured";
pub(crate) const RECORDS_STAGE_UNAVAILABLE: &str = "This phase's canvas was not captured in this execution record.";
pub(crate) const RECORDS_NULL: &str = "Not recorded";
pub(crate) fn record_ticket(ticket: &str, stage: Option<u32>) -> String {
    match stage {
        Some(stage) => format!("Ticket {ticket} · phase {stage}"),
        None => format!("Ticket {ticket}"),
    }
}
pub(crate) fn record_ticket_project(name: &str, id: &str) -> String {
    format!("Project: {name} · {id}")
}

pub(crate) mod shared_changes {
    pub const TITLE: &str = "Collaborator changes";
    pub const OPEN: &str = "Open change";
    pub const OPENING: &str = "Opening collaborator change…";
    pub const PENDING: &str = "Pending download";
    pub const READY: &str = "Downloaded";
    pub const REJECTED: &str = "Unavailable";
    pub const FAILED: &str = "The collaborator changes could not be opened or loaded.";
    pub const PATCHES: &str = "Patch series";
    pub const SNAPSHOT: &str = "Accepted source snapshot";
    pub const NO_SNAPSHOT: &str = "No accepted source snapshot is available.";
    pub const TASKS: &str = "Tasks";
    pub const DOCUMENTS: &str = "Documents";
    pub fn rejected(error: &str) -> String {
        format!("The collaborator change could not be opened: {error}")
    }
    pub fn stage(stage: u32, name: Option<&str>, base: &str) -> String {
        match name {
            Some(name) => format!("Stage {stage} · {name} · replay base {base}"),
            None => format!("Stage {stage} · replay base {base}"),
        }
    }
}

pub(crate) mod shared_stories {
    pub const TITLE: &str = "Shared stories received";
    pub const LOADING: &str = "Loading shared stories…";
    pub const EMPTY: &str = "No shared stories are available.";
    pub const FAILED: &str = "Shared stories could not be loaded.";
    pub const OPEN: &str = "Open story";
    pub const NEW_STORY: &str = "New story shared with you";
    pub const PENDING: &str = "Download starts when you open this story.";
    pub const READY: &str = "Downloaded; available offline.";
    pub const UNAVAILABLE: &str = "This story is unavailable from its source right now.";
    pub const REVOKED: &str = "If access is revoked, future updates stop; downloaded copies are not recalled.";
    pub const UNATTESTED: &str = "Unattested";
    pub const SIGNATURE_VALID: &str = "Reported evidence · signature valid; trust in its claims is separate.";
    pub const SIGNATURE_INVALID: &str = "Reported evidence · signature invalid; trust in its claims is separate.";
    pub fn source(owner: &[u8; 32], project: &str, ticket: &str) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut owner_text = String::with_capacity(64);
        for byte in owner {
            owner_text.push(char::from(DIGITS[usize::from(*byte >> 4)]));
            owner_text.push(char::from(DIGITS[usize::from(*byte & 15)]));
        }
        format!("Source owner: {owner_text} · project: {project} · ticket: {ticket}")
    }

    pub fn height(height: u64) -> String {
        format!("Publication committed at height {height} · this does not indicate freshness")
    }

    pub fn execution(execution: &str, flow: &str) -> String {
        format!("Execution: {execution} · flow: {flow}")
    }

    pub fn publication(operation: &str) -> String {
        format!("Publication: {operation}")
    }
}

pub(crate) const MOVE_HERE: &str = "Move here";
pub(crate) const CHANGE_FOLDER: &str = "Change folder";
pub(crate) const CHOOSE_FOLDER: &str = "Choose folder…";
pub(crate) const MOVE_HERE_PATH: &str = "Project folder";
pub(crate) const MOVE_HERE_SAVED: &str = "Project folder bound.";

pub(crate) mod terrain_sharing {
    pub const SHOW_DETAILS: &str = "Show details";
    pub const HIDE_DETAILS: &str = "Hide details";
    pub const DISABLED: &str = "Sharing is off for this project.";
    pub const ENABLING: &str = "Project sharing is being enabled…";
    pub const ENABLE: &str = "Enable project sharing";
    pub const ENABLE_LOCKED: &str = "Only the project owner can enable sharing.";
    pub const FAILED: &str = "Could not load project sharing.";
    pub const MEMBERS: &str = "Members";
    pub const NO_MEMBERS: &str = "No committed members yet.";
    pub const INVITE_MACHINE: &str = "Teammate machine key";
    pub const INVITE: &str = "Invite machine";
    pub const ACCEPTANCES: &str = "Waiting for your decision";
    pub const NO_ACCEPTANCES: &str = "No pending acceptances.";
    pub const APPROVE: &str = "Approve";
    pub const DENY: &str = "Deny";
    pub const REMOVE: &str = "Remove member";
    pub const COPIES_WARNING: &str = "Downloaded copies cannot be recalled.";
    pub const POWER: &str = "Total validator power";
    pub const POWER_INSTRUCTIONS: &str = "Enter a member total here, then save beside that member.";
    pub const SAVE_POWER: &str = "Save power";
    pub const PROJECT_GRANT: &str = "Share project stories";
    pub const TICKET_GRANT: &str = "Share ticket";
    pub const GRANTS_NOT_CHECKED: &str = "Grant state not checked.";
    pub const TICKETS_NOT_CHECKED: &str = "Ticket grants not checked.";
    pub const PARTICIPATION_NOT_CHECKED: &str = "Your collective participation could not be checked.";
    pub const REVOKE: &str = "Revoke";
    pub const MY_SPLIT: &str = "My machine split";
    pub const NO_CERTIFIED_MACHINES: &str = "No committed machines are available for this split.";
    pub const MACHINES_NOT_CHECKED: &str = "Certified machines could not be checked; split edits are disabled.";
    pub const SAVE_SPLIT: &str = "Save split";
    pub const VALIDATOR: &str = "Validator";
    pub const SHARING_ONLY: &str = "Sharing only";
    pub const HALTED: &str = "New commits paused — history remains available.";
    pub const NOT_CHECKED: &str = "Not checked";
    pub const WRITE_FAILED: &str = "Could not save project sharing changes.";
    pub const INVALID_MACHINE: &str = "Enter a valid paired machine key.";
    pub const INVALID_POWER: &str = "Enter a whole number for validator power.";
    pub const RULES_VERSION: &str = "Sharing policy version";
    pub const OWNER_LOCKED: &str = "Only the project owner can change collective settings.";
    pub const SPLIT_HINT: &str = "Enter one comma-separated weight for each listed machine.";
    pub const INVALID_SPLIT: &str = "Enter a positive whole-number weight for each machine.";
    pub const REGISTER_MACHINE: &str = "Admit this machine";
    pub const SPLIT_REJECTED: &str = "The latest machine split was rejected.";
    pub const SPLIT_COMMITTED: &str = "This machine split is committed.";
    pub const CERTIFICATE_COMMITTED: &str = "This machine is committed to the collective.";
    pub const CERTIFICATE_PENDING: &str = "This machine is locally admitted; commitment is pending.";
    pub const CERTIFICATE_REJECTED: &str = "This machine's collective admission was rejected.";
    pub const SPLIT_PENDING: &str = "This split is locally admitted; commitment is pending.";
    pub const LOADING: &str = "Loading project sharing…";
    pub const SET_POLICY: &str = "Set current sharing policy";
}

pub(crate) mod ticket_share {
    pub const TITLE: &str = "Share this ticket";
    pub const OPEN: &str = "Share";
    pub const CLOSE: &str = "Close sharing";
    pub const LOADING: &str = "Loading project members…";
    pub const FAILED: &str = "Project members could not be checked. Try again.";
    pub const RETRY: &str = "Retry";
    pub const DISABLED: &str = "Project sharing is off. Enable it in the project's Machines tab.";
    pub const ENABLING: &str = "Project sharing is being enabled. Try again when it is ready.";
    pub const MEMBERS: &str = "Committed project members";
    pub const NO_MEMBERS: &str = "No other committed members are available.";
    pub const GRANT: &str = "Share this ticket";
    pub const REVOKE: &str = "Revoke ticket access";
    pub const COPIES_WARNING: &str = "Downloaded copies cannot be recalled.";
    pub const OWNER_ONLY: &str = "Only the ticket owner can change its grants.";
    pub const GRANTS_NOT_CHECKED: &str = "Ticket access could not be checked; grant changes are disabled.";
    pub const SAVE_FAILED: &str = "Could not update ticket access.";
    pub const GRANT_PENDING: &str = "Grant locally admitted; committed outcome is pending.";
    pub const GRANT_COMMITTED: &str = "Ticket access change committed.";
    pub const PUBLISH: &str = "Publish";
    pub const PUBLISH_PENDING: &str = "Publication launch requested; its outcome is pending.";
    pub const OUTCOME_PENDING: &str = "Publication is still pending.";
    pub const PUBLISH_COMPLETED: &str = "Publication completed.";
    pub const PUBLISH_FAILED: &str = "The publication could not be started.";
    pub const PUBLISH_SHARING_REQUIRED: &str = "Enable project sharing before using this publication action.";
    pub const NOT_ACTIVE: &str = "This ticket is not active.";
    pub const CURRENT_UNAVAILABLE: &str = "The current ticket entry is unavailable.";
    pub const NOT_UPCOMING: &str = "The current publication is not upcoming.";
    pub const NO_PUBLICATION: &str = "This ticket has no pinned publication.";
    pub const PRIOR_WORK_MISSING: &str = "The publication needs earlier ticket work.";
    pub const PRIOR_WORK_NOT_LANDED: &str = "Earlier ticket work must land before publication.";
}
pub(crate) const ARCHIVE_PROJECT: &str = "Archive project";
pub(crate) const ARCHIVED_PROJECTS: &str = "Archived projects";
pub(crate) const ARCHIVE_PROJECT_CONFIRM: &str =
    "Hide this project and pause its routines on this machine? Your files and history stay intact.";
pub(crate) const RESTORE_PROJECT: &str = "Restore";
pub(crate) const NO_ARCHIVED_PROJECTS: &str = "No archived projects.";
pub(crate) const ARCHIVED_PROJECTS_FAILED: &str = "Could not load archived projects.";
