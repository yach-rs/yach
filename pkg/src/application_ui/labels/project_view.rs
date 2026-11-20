pub(crate) const DASHBOARD: &str = "← Dashboard";
pub(crate) const PROJECTS: &str = "Projects /";
pub(crate) const OPEN_FLYOVER: &str = "Open project overview";
pub(crate) const YACH: &str = "Yach";
pub(crate) const SHOW_EVERYTHING: &str = "Show me everything";
pub(crate) const SHOW_EVERYTHING_REQUEST: &str = "Show me everything available in this project.";
pub(crate) const USER_LOAD_FAILED: &str = "Could not load your unlocked views.";
pub(crate) const WORKSHOP: &str = "Workshop";
pub(crate) const JUST_DO_IT: &str = "Just do it";
pub(crate) const COMMANDS: &str = "Commands ⌘K";
pub(crate) const NOW: &str = "Now";
pub(crate) const FLOWS: &str = "Flows";
pub(crate) const RIVER: &str = "River";
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const TERRAIN: &str = "Terrain";
pub(crate) const MANAGE: &str = "Manage";
pub(crate) const OPEN_MANAGE_COMMAND: &str = "Open project Manage";
pub(crate) const OPEN_TERRAIN_COMMAND: &str = "Manage sharing in Terrain";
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
pub(crate) const FAILED: &str = "Could not load this project and its tickets.";
pub(crate) const EMPTY: &str = "No tickets yet.";
pub(crate) const STEER: &str = "Ask Sonya…";
pub(crate) const SONYA_SEND: &str = "Send";
pub(crate) const SONYA_BAR_IDENTITY: &str = "Sonya · chief of staff";
pub(crate) const SONYA_BAR_MARK: &str = "S";
pub(crate) const SONYA_SEND_FAILED: &str = "Could not send to Sonya. Your draft is still here.";
pub(crate) const REORDER: &str = "Reorder ticket";
pub(crate) const FILTER_ALL: &str = "All";
pub(crate) const FILTER_NEEDS_ME: &str = "needs me";
pub(crate) const FILTER_RUNNING: &str = "running";
pub(crate) const FILTER_LANDED: &str = "landed";
pub(crate) const FILTER_TASKS: &str = "tasks";
pub(crate) const TASKS: &str = "Tasks";
pub(crate) const FLYOVER_READINESS: &str = "Readiness";
pub(crate) const FLYOVER_CHANGES: &str = "Changes";
pub(crate) const FLYOVER_MACHINES: &str = "Machines";
pub(crate) const FLYOVER_ACTORS: &str = "Actors";
pub(crate) const FLYOVER_NETWORK: &str = "Network";
pub(crate) const PROJECT_KIND: &str = "· project";
pub(crate) const PROJECT_SHORTCUT: &str = "⌘P";
pub(crate) const CLOSE_PROJECT_FLYOVER: &str = "Close project overview";
pub(crate) const MACHINE_STATUS_UNAVAILABLE: &str = "Machine status is not available yet.";
pub(crate) const MACHINE_NAME: &str = "Name";
pub(crate) const MACHINE_KEY: &str = "Machine key";
pub(crate) const PUBLIC_IDENTITY_UNAVAILABLE: &str = "Public identity is unavailable.";
pub(crate) const PUBLIC_NAME_UNAVAILABLE: &str = "Public name: not set.";
pub(crate) const PUBLIC_ID_UNAVAILABLE: &str = "Public ID: not available.";
pub(crate) fn public_name(name: &str) -> String {
    format!("Public name: {name}")
}
pub(crate) fn public_id(id: &str) -> String {
    format!("Public ID: {id}")
}
pub(crate) const NO_ADMITTED_PEERS: &str = "No admitted peers.";

pub(crate) fn machine_fact(label: &str, value: &str) -> String {
    format!("{label}: {value}")
}

pub(crate) fn admitted_peers(count: usize) -> String {
    format!("Admitted peers: {count}")
}
pub(crate) const NO_MATCHES: &str = "No matching tickets.";
pub(crate) const NO_TASKS: &str = "No matching tasks.";
pub(crate) const TASKS_FAILED: &str = "Could not load tasks.";
pub(crate) const CANVAS_FAILED: &str = "Could not load this project layout or its data.";
pub(crate) const TASK_SUCCEEDED: &str = "Succeeded";
pub(crate) const TASK_FAILED: &str = "Failed";
pub(crate) const TASK_ABORTED: &str = "Aborted";
pub(crate) const TASK_NO_RESULT: &str = "No runs yet";
pub(crate) const CACHE_LOADING: &str = "Loading cache mappings…";
pub(crate) const CACHE_EMPTY: &str = "No cache mappings declared.";
pub(crate) const CACHE_LABEL: &str = "Label";
pub(crate) const CACHE_SOURCE: &str = "Source directory (absolute path)";
pub(crate) const CACHE_DESTINATION: &str = "Destination (relative to workspace)";
pub(crate) const CACHE_CHOOSE_MODE: &str = "Choose how to attach this cache:";
pub(crate) const CACHE_LINK: &str = "Link";
pub(crate) const CACHE_COPY: &str = "Copy";
pub(crate) const CACHE_REMOVE: &str = "Remove";
pub(crate) const CACHE_SAVE: &str = "Save";
pub(crate) const CACHE_MODE_REQUIRED: &str = "Choose Link or Copy.";
pub(crate) const CACHE_FIELDS_REQUIRED: &str = "Enter a label, source and destination.";
pub(crate) const CACHE_COMMAND: &str = "Edit project caches";
pub(crate) const CACHE_PENDING: &str = "Saving changes…";
pub(crate) const CACHE_SAVED: &str = "Cache mappings updated.";
pub(crate) const CACHE_LOAD_FAILED: &str = "Could not load cache mappings. Try again.";
pub(crate) const CACHE_WRITE_FAILED: &str = "Could not update the cache mapping.";
pub(crate) const CACHE_REFRESH_FAILED: &str = "Change saved, but the cache list could not be refreshed. Try again.";
pub(crate) const CACHE_RETRY: &str = "Retry list";
pub(crate) const CACHE_CLOSE: &str = "Close";
pub(crate) const HERE: &str = "This machine";
pub(crate) const SONYA_KEY_UNAVAILABLE: &str = "Sonya key: not reported yet.";
pub(crate) const CERTIFICATION_UNAVAILABLE: &str = "Machine certification: not reported.";
pub(crate) const CERTIFIED: &str = "Machine key: certified.";
pub(crate) const NOT_CERTIFIED: &str = "Machine key: not certified for this user.";
pub(crate) const PEER_ADMITTED: &str = "Transport: admitted.";
pub(crate) const PEER_NOT_ADMITTED: &str = "Transport: not admitted locally.";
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
pub(crate) const TICKET_CURRENT_MACHINES: &str =
    "Machines reported now. These are current facts, not this ticket's historical placement.";
pub(crate) const PAIR_ANOTHER_MACHINE: &str = "Pair another machine";
pub(crate) const REPO_HUB: &str = "Repository";
pub(crate) const DELIVERY_PORTS: &str = "Delivery ports";
pub(crate) const REPO_UNAVAILABLE: &str = "Repository status is unavailable.";
pub(crate) const PROJECT_ROOT_AVAILABLE: &str = "Local project directory: available.";
pub(crate) const PROJECT_ROOT_INVALID: &str = "Local project directory: invalid.";
pub(crate) const PROJECT_ROOT_NOT_CHOSEN: &str = "No local project directory chosen.";
pub(crate) const PROJECT_ROOT_UNAVAILABLE: &str = "Local project directory: unavailable.";
pub(crate) const DIRTY_UNAVAILABLE: &str = "Uncommitted files: unavailable.";
pub(crate) const COMPARISON_UNBORN: &str = "Project base has no commits yet.";
pub(crate) const COMPARISON_MISSING_REF: &str = "Your copy has no stage ref yet.";
pub(crate) const COMPARISON_TRUNCATED: &str = "Comparison is too large to count exactly.";
pub(crate) const COMPARISON_BASE_UNAVAILABLE: &str = "No comparison base is recorded.";
pub(crate) const COMPARISON_BASE_READ_FAILED: &str = "Comparison base: unavailable.";
pub(crate) const COMPARISON_BASE_MISSING: &str = "The recorded base branch no longer exists.";
pub(crate) const PUSHER_AVAILABLE: &str = "Pusher: available.";
pub(crate) const PUSHER_INVALID: &str = "Pusher: invalid configuration.";
pub(crate) const PUSHER_NOT_CHOSEN: &str = "Pusher: no pusher chosen.";
pub(crate) const PUSHER_UNAVAILABLE: &str = "Pusher: unavailable.";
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
pub(crate) const STAGES_UNAVAILABLE: &str = "Stage placement is unavailable.";
pub(crate) const GATE_CONTROLLER_UNAVAILABLE: &str = "Gate controller machine: not reported.";
pub(crate) const TASK_HOST_UNAVAILABLE: &str = "Task machine placement is not reported.";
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

pub(crate) fn stage_target(key: &str) -> String {
    format!("Target machine: {key}")
}

pub(crate) fn placed_stage(ticket: &str, stage: u32, flow: Option<&str>) -> String {
    match flow {
        Some(flow) => format!("{ticket} · stage {stage} · {flow}"),
        None => format!("{ticket} · stage {stage}"),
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
pub(crate) const RECORDS_TERRAIN_UNAVAILABLE: &str = "Terrain was not captured for this execution.";
pub(crate) const RECORDS_STAGE_UNAVAILABLE: &str = "This stage's canvas was not captured in this execution record.";
pub(crate) const RECORDS_NULL: &str = "Not recorded";
pub(crate) fn record_ticket(ticket: &str, stage: Option<u32>) -> String {
    match stage {
        Some(stage) => format!("Ticket {ticket} · stage {stage}"),
        None => format!("Ticket {ticket}"),
    }
}
pub(crate) fn record_ticket_project(name: &str, id: &str) -> String {
    format!("Project: {name} · {id}")
}

pub(crate) mod shared_stories {
    pub(crate) const TITLE: &str = "Shared stories received";
    pub(crate) const LOADING: &str = "Loading shared stories…";
    pub(crate) const EMPTY: &str = "No shared stories are available.";
    pub(crate) const FAILED: &str = "Shared stories could not be loaded.";
    pub(crate) const OPEN: &str = "Open story";
    pub(crate) const NEW_STORY: &str = "New story shared with you";
    pub(crate) const PENDING: &str = "Download starts when you open this story.";
    pub(crate) const READY: &str = "Downloaded; available offline.";
    pub(crate) const UNAVAILABLE: &str = "This story is unavailable from its source right now.";
    pub(crate) const REVOKED: &str = "If access is revoked, future updates stop; downloaded copies are not recalled.";
    pub(crate) const UNATTESTED: &str = "Unattested";
    pub(crate) const SIGNATURE_VALID: &str = "Reported evidence · signature valid; trust in its claims is separate.";
    pub(crate) const SIGNATURE_INVALID: &str =
        "Reported evidence · signature invalid; trust in its claims is separate.";
    pub(crate) fn source(owner: &[u8; 32], project: &str, ticket: &str) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut owner_text = String::with_capacity(64);
        for byte in owner {
            owner_text.push(char::from(DIGITS[usize::from(*byte >> 4)]));
            owner_text.push(char::from(DIGITS[usize::from(*byte & 15)]));
        }
        format!("Source owner: {owner_text} · project: {project} · ticket: {ticket}")
    }

    pub(crate) fn height(height: u64) -> String {
        format!("Publication committed at height {height} · this does not indicate freshness")
    }

    pub(crate) fn execution(execution: &str, flow: &str) -> String {
        format!("Execution: {execution} · flow: {flow}")
    }

    pub(crate) fn publication(operation: &str) -> String {
        format!("Publication: {operation}")
    }
}

pub const MOVE_HERE: &str = "Move here";
pub const MOVE_HERE_PATH: &str = "Project folder";
pub const MOVE_HERE_SAVED: &str = "Project folder bound.";

pub(crate) mod terrain_sharing {
    pub(crate) const TITLE: &str = "Project sharing";
    pub(crate) const DISABLED: &str = "Sharing is off for this project.";
    pub(crate) const ENABLING: &str = "Project sharing is being enabled…";
    pub(crate) const ENABLE: &str = "Enable project sharing";
    pub(crate) const ENABLE_LOCKED: &str = "Only the project owner can enable sharing.";
    pub(crate) const FAILED: &str = "Could not load project sharing.";
    pub(crate) const MEMBERS: &str = "Members";
    pub(crate) const NO_MEMBERS: &str = "No committed members yet.";
    pub(crate) const INVITE_MACHINE: &str = "Teammate machine key";
    pub(crate) const INVITE: &str = "Invite machine";
    pub(crate) const ACCEPTANCES: &str = "Waiting for your decision";
    pub(crate) const NO_ACCEPTANCES: &str = "No pending acceptances.";
    pub(crate) const APPROVE: &str = "Approve";
    pub(crate) const DENY: &str = "Deny";
    pub(crate) const REMOVE: &str = "Remove member";
    pub(crate) const COPIES_WARNING: &str = "Downloaded copies cannot be recalled.";
    pub(crate) const POWER: &str = "Total validator power";
    pub(crate) const POWER_INSTRUCTIONS: &str = "Enter a member total here, then save beside that member.";
    pub(crate) const SAVE_POWER: &str = "Save power";
    pub(crate) const PROJECT_GRANT: &str = "Share project stories";
    pub(crate) const TICKET_GRANT: &str = "Share ticket";
    pub(crate) const GRANTS_NOT_CHECKED: &str = "Grant state not checked.";
    pub(crate) const TICKETS_NOT_CHECKED: &str = "Ticket grants not checked.";
    pub(crate) const PARTICIPATION_NOT_CHECKED: &str = "Your collective participation could not be checked.";
    pub(crate) const REVOKE: &str = "Revoke";
    pub(crate) const MY_SPLIT: &str = "My machine split";
    pub(crate) const NO_CERTIFIED_MACHINES: &str = "No committed machines are available for this split.";
    pub(crate) const MACHINES_NOT_CHECKED: &str = "Certified machines could not be checked; split edits are disabled.";
    pub(crate) const SAVE_SPLIT: &str = "Save split";
    pub(crate) const VALIDATOR: &str = "Validator";
    pub(crate) const SHARING_ONLY: &str = "Sharing only";
    pub(crate) const HALTED: &str = "New commits paused — history remains available.";
    pub(crate) const NOT_CHECKED: &str = "Not checked";
    pub(crate) const WRITE_FAILED: &str = "Could not save project sharing changes.";
    pub(crate) const INVALID_MACHINE: &str = "Enter a valid paired machine key.";
    pub(crate) const INVALID_POWER: &str = "Enter a whole number for validator power.";
    pub(crate) const RULES_VERSION: &str = "Sharing policy version";
    pub(crate) const OWNER_LOCKED: &str = "Only the project owner can change collective settings.";
    pub(crate) const SPLIT_HINT: &str = "Enter one comma-separated weight for each listed machine.";
    pub(crate) const INVALID_SPLIT: &str = "Enter a positive whole-number weight for each machine.";
    pub(crate) const REGISTER_MACHINE: &str = "Admit this machine";
    pub(crate) const SPLIT_REJECTED: &str = "The latest machine split was rejected.";
    pub(crate) const SPLIT_COMMITTED: &str = "This machine split is committed.";
    pub(crate) const CERTIFICATE_COMMITTED: &str = "This machine is committed to the collective.";
    pub(crate) const CERTIFICATE_PENDING: &str = "This machine is locally admitted; commitment is pending.";
    pub(crate) const CERTIFICATE_REJECTED: &str = "This machine's collective admission was rejected.";
    pub(crate) const SPLIT_PENDING: &str = "This split is locally admitted; commitment is pending.";
    pub(crate) const LOADING: &str = "Loading project sharing…";
    pub(crate) const SET_POLICY: &str = "Set current sharing policy";
}

pub(crate) mod ticket_share {
    pub(crate) const TITLE: &str = "Share this ticket";
    pub(crate) const OPEN: &str = "Share";
    pub(crate) const CLOSE: &str = "Close sharing";
    pub(crate) const LOADING: &str = "Loading project members…";
    pub(crate) const FAILED: &str = "Project members could not be checked. Try again.";
    pub(crate) const RETRY: &str = "Retry";
    pub(crate) const DISABLED: &str = "Project sharing is off. Enable it in the project's Terrain tab.";
    pub(crate) const ENABLING: &str = "Project sharing is being enabled. Try again when it is ready.";
    pub(crate) const MEMBERS: &str = "Committed project members";
    pub(crate) const NO_MEMBERS: &str = "No other committed members are available.";
    pub(crate) const GRANT: &str = "Share this ticket";
    pub(crate) const REVOKE: &str = "Revoke ticket access";
    pub(crate) const COPIES_WARNING: &str = "Downloaded copies cannot be recalled.";
    pub(crate) const OWNER_ONLY: &str = "Only the ticket owner can change its grants.";
    pub(crate) const GRANTS_NOT_CHECKED: &str = "Ticket access could not be checked; grant changes are disabled.";
    pub(crate) const SAVE_FAILED: &str = "Could not update ticket access.";
    pub(crate) const GRANT_PENDING: &str = "Grant locally admitted; committed outcome is pending.";
    pub(crate) const GRANT_COMMITTED: &str = "Ticket access change committed.";
    pub(crate) const PUBLISH: &str = "Publish";
    pub(crate) const PUBLISH_PENDING: &str = "Publication launch requested; its outcome is pending.";
    pub(crate) const OUTCOME_PENDING: &str = "Publication is still pending.";
    pub(crate) const PUBLISH_COMPLETED: &str = "Publication completed.";
    pub(crate) const PUBLISH_FAILED: &str = "The publication could not be started.";
    pub(crate) const PUBLISH_SHARING_REQUIRED: &str = "Enable project sharing before using this publication action.";
    pub(crate) const NOT_ACTIVE: &str = "This ticket is not active.";
    pub(crate) const CURRENT_UNAVAILABLE: &str = "The current ticket entry is unavailable.";
    pub(crate) const NOT_UPCOMING: &str = "The current publication is not upcoming.";
    pub(crate) const NO_PUBLICATION: &str = "This ticket has no pinned publication.";
    pub(crate) const PRIOR_WORK_MISSING: &str = "The publication needs earlier ticket work.";
    pub(crate) const PRIOR_WORK_NOT_LANDED: &str = "Earlier ticket work must land before publication.";
    pub(crate) const NETWORK_SHARING_UNAVAILABLE: &str = "Sharing membership could not be checked.";
    pub(crate) const NETWORK_SHARING_DISABLED: &str = "Project sharing is not enabled.";
    pub(crate) const NETWORK_SHARING_ENABLING: &str = "Project sharing is being enabled.";
    pub(crate) const NETWORK_SHARING_ACTIVITY: &str = "Committed sharing invitations and decisions";
    pub(crate) const NETWORK_SHARING_NOT_CHECKED: &str = "Committed invitation state could not be checked.";
    pub(crate) const NETWORK_SHARING_EMPTY: &str = "No committed invitation or membership decision.";
    pub(crate) const NETWORK_INVITATION_PENDING: &str = "Invitation awaiting acceptance";
    pub(crate) const NETWORK_DECISION_PENDING: &str = "Acceptance awaiting the owner's decision";
    pub(crate) const NETWORK_MEMBER_APPROVED: &str = "Membership approval committed";
    pub(crate) const NETWORK_MEMBER_DECLINED: &str = "Membership denial committed";
}
