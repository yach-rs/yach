pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const OPEN_FLYOVER: &str = "Open project overview";
pub(crate) const YACH: &str = "Yach";
pub(crate) const SHOW_EVERYTHING: &str = "Show me everything";
pub(crate) const SHOW_EVERYTHING_REQUEST: &str = "Show me everything available in this project.";
pub(crate) const USER_LOAD_FAILED: &str = "Could not load your unlocked views.";
pub(crate) const JUST_DO_IT: &str = "Just do it";
pub(crate) const NEW_TICKET: &str = "New ticket";
pub(crate) const NEW_TICKET_TITLE: &str = "Title";
pub(crate) const NEW_TICKET_TITLE_HINT: &str = "What is this ticket for?";
pub(crate) const NEW_TICKET_FLOWS: &str = "Phase set";
pub(crate) const NEW_TICKET_RETRY: &str = "Try again";
pub(crate) const NEW_TICKET_OPEN_WORKSHOP: &str = "Open the Workshop";
pub(crate) const NEW_TICKET_FLOWS_EMPTY_HINT: &str =
    "Bring a flow you already use in the Workshop's Phases room and link it here, then come back.";
pub(crate) const NEW_TICKET_FLOWS_LOADING: &str = "Loading linked phase sets…";
pub(crate) const NEW_TICKET_FLOWS_FAILED: &str = "Could not load this project's linked phase sets.";
pub(crate) const NEW_TICKET_FLOWS_EMPTY: &str = "This project has no linked phase sets yet.";
pub(crate) const NEW_TICKET_ADD: &str = "Add";
pub(crate) const NEW_TICKET_PUBLISH: &str = "Publish when the last phase lands";
pub(crate) const NEW_TICKET_PUBLICATION_FAILED: &str = "Could not load this project's publication.";
pub(crate) fn new_ticket_uncommitted(files: usize) -> String {
    if files == 1 {
        "1 uncommitted change won't be in this ticket: its phases start from your last commit.".to_owned()
    } else {
        format!("{files} uncommitted changes won't be in this ticket: its phases start from your last commit.")
    }
}
pub(crate) fn new_ticket_uncommitted_at_least(files: usize) -> String {
    format!("At least {files} uncommitted changes won't be in this ticket: its phases start from your last commit.")
}
pub(crate) const NEW_TICKET_CREATE: &str = "Create";
pub(crate) const NEW_TICKET_CANCEL: &str = "Cancel";
pub(crate) const NEW_TICKET_CREATING: &str = "Creating the ticket…";
pub(crate) const NEW_TICKET_TITLE_REQUIRED: &str = "Give the ticket a title.";
pub(crate) const NEW_TICKET_STAGE_REQUIRED: &str = "Choose a phase set.";
pub(crate) const STAGE_MOVE_UP: &str = "Move up";
pub(crate) const STAGE_MOVE_DOWN: &str = "Move down";
pub(crate) const STAGE_REMOVE: &str = "Remove";
pub(crate) const GATE_USER_OPEN: &str = "You open the gate";
pub(crate) const GATE_QUORUM: &str = "Reviewer quorum opens the gate";
pub(crate) const UNNAMED_FLOW: &str = "Unnamed flow";
/// A numbered stage in a ticket's sequence.
pub(crate) fn numbered_stage(position: usize, name: &str) -> String {
    format!("{position}. {name}")
}
/// A stage set's stages, in order, as one line.
pub(crate) fn stage_chain(names: &[String]) -> String {
    names.join(" › ")
}
pub(crate) const NOW: &str = "Now";
pub(crate) const CHANGES: &str = "Work";
pub(crate) const CHANGE_MAP: &str = "Change map";
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const MACHINES: &str = "Machines";
pub(crate) const MANAGE: &str = "Manage";
pub(crate) const OPEN_MANAGE_COMMAND: &str = "Open project Manage";
pub(crate) const OPEN_TERRAIN_COMMAND: &str = "Manage sharing in Machines";
pub(crate) const MANAGE_LOADING: &str = "Connecting to Sonya…";
pub(crate) const MANAGE_FAILED: &str = "Could not connect to Sonya. Try again.";
pub(crate) const MANAGE_RETRY: &str = "Retry";
pub(crate) const TERRAIN_SHOW_DETAILS: &str = "Show placement details";
pub(crate) const TERRAIN_HIDE_DETAILS: &str = "Hide placement details";
pub(crate) const MANAGE_SHOW_DETAILS: &str = "Show project details";
pub(crate) const MANAGE_HIDE_DETAILS: &str = "Hide project details";
pub(crate) const MANAGE_PROVIDER_REQUIRED: &str = "Choose a provider to talk to Sonya.";
pub(crate) const TICKETS: &str = "Tickets";
pub(crate) const LOADING: &str = "Loading project…";
pub(crate) const LOADING_TICKETS: &str = "Loading tickets…";
pub(crate) const LOADING_ROUTINES: &str = "Loading routines…";
pub(crate) const LOADING_CHANGE_MAP: &str = "Loading the change map…";
pub(crate) const CHANGE_MAP_UNAVAILABLE: &str = "The project's history can't be read.";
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
pub(crate) fn change_map_following(branch: &str, branches: usize) -> String {
    match branches {
        1 => format!("Base: {branch} · 1 branch"),
        count => format!("Base: {branch} · {count} branches"),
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
pub(crate) const THIS_MACHINE_AND_PEERS: &str = "This machine and peers";
pub(crate) const REPOSITORY_AND_DELIVERY: &str = "Repository and delivery";
pub(crate) const BUILDS: &str = "Builds";
pub(crate) const BUILD_LOG_DIR: &str = "Build logs folder";
pub(crate) const BUILD_LOG_DIR_SAVE: &str = "Save";
pub(crate) const BUILD_LOG_DIR_SAVE_FAILED: &str = "Could not save the build logs folder.";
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
pub(crate) const NEW_ROUTINE_CREATE: &str = "Create routine";
pub(crate) const NEW_ROUTINE_FAILED: &str = "Could not create the routine. Check the schedule and try again.";
pub(crate) const FLYOVER_READINESS: &str = "Readiness";
pub(crate) const FLYOVER_CHANGES: &str = "Changes";
pub(crate) const FLYOVER_ACTORS: &str = "Actors";
/// The project panel's section for the project folder: its checked-out branch and this machine.
pub(crate) const THIS_FOLDER: &str = "This folder";
pub(crate) const CLOSE_PROJECT_FLYOVER: &str = "Close project overview";
pub(crate) const MACHINE_STATUS_UNAVAILABLE: &str = "Machine status is not available yet.";
pub(crate) const MACHINE_NAME: &str = "Name";
pub(crate) const MACHINE_KEY: &str = "Machine key";
pub(crate) const NO_ADMITTED_PEERS: &str = "No admitted peers.";

pub(crate) fn machine_fact(label: &str, value: &str) -> String {
    format!("{label}: {value}")
}

pub(crate) fn admitted_peers(count: usize) -> String {
    format!("Admitted peers: {count}")
}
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
pub(crate) const HERE: &str = "This machine";
pub(crate) const SONYA_KEY_UNAVAILABLE: &str = "Sonya key: not reported yet.";
pub(crate) const CERTIFICATION_UNAVAILABLE: &str = "Machine certification: not reported.";
pub(crate) const CERTIFIED: &str = "Machine key: certified.";
pub(crate) const NOT_CERTIFIED: &str = "Machine key: not certified for this user.";
pub(crate) fn sonya_key(key: &str) -> String {
    format!("Sonya key: {key}")
}
pub(crate) const PLACEMENT_UNAVAILABLE: &str = "Session and working directory: not reported yet.";
pub(crate) const ROOT_UNAVAILABLE: &str = "Root state is unavailable. It is not assumed to be rootless.";
pub(crate) const ROOT_REMOTE: &str =
    "Root: none on this machine (rootless). Root-controlled actions need a root-holding interactive machine.";
pub(crate) const ROOT_PLAINTEXT: &str = "Root: held on this machine, unencrypted.";
pub(crate) const ROOT_LOCKED: &str = "Root: held on this machine, locked.";
pub(crate) const ROOT_UNLOCKED: &str = "Root: held on this machine, unlocked.";
pub(crate) const STAGE_PLACEMENT: &str = "Where it runs";
pub(crate) const RUNS_ON_LOCAL_DEFAULT: &str = "Runs on this machine.";
pub(crate) const PAIR_ANOTHER_MACHINE: &str = "Pair another machine";
pub(crate) const REPO_HUB: &str = "Repository";
pub(crate) const DELIVERY_PORTS: &str = "Publishes to";
pub(crate) const REPO_UNAVAILABLE: &str = "Repository status is unavailable.";
pub(crate) const PROJECT_ROOT_AVAILABLE: &str = "Local directory ready";
pub(crate) const PROJECT_ROOT_INVALID: &str = "Local directory is not a valid repository";
pub(crate) const PROJECT_ROOT_NOT_CHOSEN: &str = "No local directory chosen";
pub(crate) const PROJECT_ROOT_UNAVAILABLE: &str = "Local directory can't be read";
pub(crate) const DIRTY_UNAVAILABLE: &str = "Uncommitted files: unavailable.";
pub(crate) const COMPARISON_UNBORN: &str = "Project base has no commits yet.";
pub(crate) const COMPARISON_MISSING_REF: &str = "Your copy has no stage ref yet.";
pub(crate) const COMPARISON_TRUNCATED: &str = "Comparison is too large to count exactly.";
pub(crate) const COMPARISON_BASE_UNAVAILABLE: &str = "No comparison base is recorded.";
pub(crate) const COMPARISON_BASE_READ_FAILED: &str = "Comparison base: unavailable.";
pub(crate) const COMPARISON_BASE_MISSING: &str = "The recorded base branch no longer exists.";
pub(crate) const PUSHER_AVAILABLE: &str = "Pusher ready";
pub(crate) const PUSHER_INVALID: &str = "Pusher settings are invalid";
pub(crate) const PUSHER_NOT_CHOSEN: &str = "Nowhere yet";
pub(crate) const PUSHER_UNAVAILABLE: &str = "Pusher can't be read";
pub(crate) const KNOWN_KEYS: &str = "Known keys";
pub(crate) const KNOWN_KEYS_UNAVAILABLE: &str = "Your key: unavailable.";
pub(crate) const KEY_NOT_REPORTED: &str = "Your key: not reported on this rootless machine.";

pub(crate) fn dirty_files(files: usize) -> String {
    format!("Uncommitted files: {files}")
}

pub(crate) fn dirty_at_least(at_least: usize) -> String {
    format!("Uncommitted files: at least {at_least}")
}

pub(crate) fn comparison_counts(ahead: usize, behind: usize) -> String {
    format!("Your copy: {ahead} ahead, {behind} behind the project base.")
}

pub(crate) fn user_key(key: &str) -> String {
    format!("Your key: {key}")
}

pub(crate) fn key_hex(key: &[u8; 32]) -> String {
    key.iter().map(|byte| format!("{byte:02x}")).collect()
}
pub(crate) const STAGES_UNAVAILABLE: &str = "Phase placement is unavailable.";
pub(crate) const GATE_CONTROLLER_UNAVAILABLE: &str = "Gate controller machine: not reported.";
pub(crate) const TARGET_NOT_IN_INVENTORY: &str = "Target machine details and availability are unavailable.";
pub(crate) const DEFAULT_MACHINE_UNAVAILABLE: &str = "Ticket's local default: machine identity unavailable.";
pub(crate) const STAGE_LOCAL_DEFAULT: &str = "Target machine: ticket's local default.";
pub(crate) const STAGE_BASE_UNAVAILABLE: &str = "Known base commit: not recorded.";
pub(crate) const DELEGATION_PREPARED: &str = "Remote flow: prepared.";
pub(crate) const DELEGATION_START_ATTEMPTED: &str = "Remote flow: start requested.";
pub(crate) const DELEGATION_FAILED: &str = "Remote flow: failed.";
pub(crate) const DELEGATION_RUNNING: &str = "Remote flow: running.";
pub(crate) const DELEGATION_FINISHED: &str = "Remote flow: finished.";
pub(crate) const DELEGATION_LANDED: &str = "Remote flow: landed.";
pub(crate) const DELEGATION_UNKNOWN: &str = "Remote flow: status unavailable.";
pub(crate) const REVIEW_UNAVAILABLE: &str = "Remote review: unavailable.";
pub(crate) const REVIEW_AVAILABLE: &str = "Remote review: available.";

pub(crate) fn delegation_id(id: &str) -> String {
    format!("Delegation: {id}")
}

pub(crate) fn comparison_base(base: &str) -> String {
    format!("Comparison base: {base}")
}

pub(crate) fn runs_on_here(name: &str) -> String {
    format!("Runs on {name} (this machine).")
}

pub(crate) fn runs_on(key: &str) -> String {
    format!("Runs on {key}.")
}

pub(crate) fn stage_target(key: &str) -> String {
    format!("Target machine: {key}")
}

pub(crate) fn placed_stage(ticket: &str, stage: u32, flow: Option<&str>) -> String {
    match flow {
        Some(flow) => format!("{ticket} · phase {stage} · {flow}"),
        None => format!("{ticket} · phase {stage}"),
    }
}

pub(crate) fn stage_base(commit: &str) -> String {
    format!("Known base commit: {commit}")
}
pub(crate) const RECORDS_COMMAND: &str = "Open execution records";
pub(crate) const RECORDS_TITLE: &str = "Execution records";
pub(crate) const RECORDS_LOADING: &str = "Loading execution records…";
pub(crate) const RECORDS_EMPTY: &str = "No execution records found.";
pub(crate) const RECORDS_UNAVAILABLE_PEER: &str = "Records unavailable from machine:";
pub(crate) const RECORDS_TRUNCATED: &str = "Some remote records are not shown because the listing reached its limit.";
pub(crate) const RECORDS_REMOTE_MACHINE: &str = "Machine:";
pub(crate) const RECORDS_FAILED: &str = "Execution records could not be loaded.";
pub(crate) const RECORDS_BACK: &str = "Back to project";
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
pub(crate) const MOVE_HERE_PATH: &str = "Project folder";
pub(crate) const MOVE_HERE_SAVED: &str = "Project folder bound.";

pub(crate) mod terrain_sharing {
    pub const TITLE: &str = "Project sharing";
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
