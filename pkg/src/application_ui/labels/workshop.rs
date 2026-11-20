// --- domain errors (subtask 02) ---
pub(crate) const CONFIG_DIRECTORY_REQUIRED: &str = "Workshop requires a configuration directory";
pub(crate) const NOT_FOUND: &str = "Workshop record was not found";
pub(crate) const INVALID_INPUT: &str = "Workshop input is invalid";
// --- bill evidence (subtask 14) ---
pub(crate) const EVIDENCE_UNAVAILABLE: &str = "Workshop Bill evidence could not be verified";
pub(crate) const INVALID_TRANSITION: &str = "Workshop transition is invalid";
pub(crate) const UNKNOWN_PAYLOAD_VERSION: &str = "Workshop payload version is not supported";
pub(crate) const STALE_TARGET: &str = "Workshop target changed since it was read";
pub(crate) const STORAGE: &str = "Workshop storage failed";
pub(crate) const SERIALIZATION: &str = "Workshop data could not be encoded or decoded";
pub(crate) const DISPATCH: &str = "Workshop dispatch failed";
pub(crate) const AUTH: &str = "Workshop authentication failed";
pub(crate) const CHANNEL_SEND: &str = "Workshop request could not be sent";
pub(crate) const CHANNEL_RECEIVE: &str = "Workshop response could not be received";
// --- links (subtask 07) ---
pub(crate) const STALE_REVISION: &str = "The accepted work has changed since approval";
pub(crate) const ALREADY_LINKED: &str = "This work is already linked to the project";
pub(crate) const APPLICATION_PENDING: &str = "The work is still waiting to be applied";
// --- tasks apply (subtask 09) ---
pub(crate) const TASK_UNAVAILABLE: &str = "Task unavailable";
pub(crate) const TASK_REVISION_NOT_APPLIED: &str = "Revision not applied";
pub(crate) const TASK_NOT_OWNER_LOCAL: &str = "Task is not owned by this machine";
pub(crate) const TASK_HANDOFF_IN_PROGRESS: &str = "Task handoff is in progress";
// --- publication apply (subtask 10) ---
pub(crate) const PUBLICATION_PROFILE_NAME_TAKEN: &str = "A publication profile with this name already exists";
pub(crate) const PUBLICATION_APPLY_FAILED: &str = "The publication profile could not be applied";
pub(crate) fn publication_profile_name(item: &str, link: &str, revision: i64) -> String {
    format!("Workshop publication {item} {link} {revision}")
}
// --- stages apply (subtask 08) ---
pub(crate) const APPLY_INVALID_STAGE: &str = "The stage definition is invalid";
pub(crate) const APPLY_INVALID_GATE: &str = "The selected gate policy is unavailable for this project";
pub(crate) const APPLY_PERMISSION_READ_FAILED: &str = "Project permission sets could not be read";
pub(crate) const APPLY_UNKNOWN_PERMISSION_SET: &str = "A selected permission set is unavailable for this project";
// --- researchers (subtask 03) ---
pub(crate) const SERVICE_PUBLISH_FAILED: &str = "Workshop service could not be published";
pub(crate) const RESEARCHER_UNAVAILABLE: &str =
    "The researcher session could not be started with the configured provider";
pub(crate) const SUBMITTER_MISMATCH: &str = "This session is not authorized to submit for this Workshop room";
pub(crate) const IDENTITY_SERVICE_UNAVAILABLE: &str = "Researcher identity verification is unavailable";
pub(crate) const IDENTITY_RESOLUTION: &str = "The Workshop session identity could not be resolved";
pub(crate) const STAGE_RESEARCHER_NAME: &str = "Stage researcher";
pub(crate) const STAGE_RESEARCHER_TITLE: &str = "Stage design researcher";
pub(crate) const STAGE_RESEARCHER_DESCRIPTION: &str = "Researches ticket stages and decisions";
pub(crate) const TASK_RESEARCHER_NAME: &str = "Task researcher";
pub(crate) const TASK_RESEARCHER_TITLE: &str = "Project task researcher";
pub(crate) const TASK_RESEARCHER_DESCRIPTION: &str = "Researches project upkeep tasks";
pub(crate) const PUBLICATION_RESEARCHER_NAME: &str = "Publication researcher";
pub(crate) const PUBLICATION_RESEARCHER_TITLE: &str = "Publication researcher";
pub(crate) const PUBLICATION_RESEARCHER_DESCRIPTION: &str = "Researches publication history";
pub(crate) const CONTEXT_RESEARCHER_NAME: &str = "Context researcher";
pub(crate) const CONTEXT_RESEARCHER_TITLE: &str = "Project context researcher";
pub(crate) const CONTEXT_RESEARCHER_DESCRIPTION: &str = "Researches project context";
pub(crate) const TERRAIN_RESEARCHER_NAME: &str = "Terrain researcher";
pub(crate) const TERRAIN_RESEARCHER_TITLE: &str = "Project terrain researcher";
pub(crate) const TERRAIN_RESEARCHER_DESCRIPTION: &str = "Researches paired machines and provider limits";
// --- readiness (subtask 04) ---
pub(crate) const READINESS_DEFINITION: &str = "Flow definition is present";
pub(crate) const READINESS_SCHEDULE: &str = "Schedule is valid";
pub(crate) const READINESS_PUBLICATION: &str = "Publication settings are valid";
pub(crate) const READINESS_KNOWLEDGE: &str = "Knowledge is available";
pub(crate) const READINESS_MACHINE: &str = "Machine is admitted";
pub(crate) const READINESS_BASELINE: &str = "Baseline execution is available";
pub(crate) const READINESS_DEFINITION_MISSING: &str = "Flow definition is empty";
pub(crate) const READINESS_SCHEDULE_MISSING: &str = "Schedule is invalid";
pub(crate) const READINESS_PUBLICATION_MISSING: &str = "Publication settings are invalid or unavailable";
pub(crate) const READINESS_KNOWLEDGE_MISSING: &str = "Knowledge item was not found";
pub(crate) const READINESS_KNOWLEDGE_UNAVAILABLE: &str = "Knowledge is unavailable";
// --- context delivery (subtask 11) ---
pub(crate) const CONTEXT_GUIDANCE_HEADING: &str = "\n\n## Guidance";
pub(crate) const CONTEXT_KNOWLEDGE_HEADING: &str = "\n\n## Knowledge IDs";
pub(crate) const CONTEXT_DELIVERY_UNAVAILABLE: &str = "Context delivery is unavailable";
pub(crate) const READINESS_MACHINE_MISSING: &str = "Machine is not admitted or is unavailable";
pub(crate) const READINESS_BASELINE_UNAVAILABLE: &str =
    "Baseline is unavailable. A fresh baseline and candidate may be run under comparable inputs.";
// --- trials (subtask 05) ---
pub(crate) const TRIAL_NOT_SUPPORTED: &str = "Trials for this Workshop room are not supported yet";
// --- acceptance (subtask 07) ---
pub(crate) const TRIAL_DOES_NOT_SUPPORT_ACCEPTANCE: &str = "This trial does not support acceptance";
// --- publication trial (subtask 06) ---
pub(crate) const PUBLICATION_BASELINE_MISSING: &str = "No retained publications are available for the baseline.";
pub(crate) const PUBLICATION_FRESH_BASELINE: &str = "A fresh baseline is needed.";
pub(crate) fn unexpected_response(expected: &str, actual: &str) -> String {
    format!("Workshop expected response {expected}, received {actual}")
}

// --- review fixes ---
pub(crate) const TRIAL_RUNTIME_FAILED: &str = "Workshop trial operation failed";
pub(crate) const FLOW_ACTIVE_RESPONSE: &str = "Flow active-execution response";
pub(crate) const FLOW_TERMINAL_RESPONSE: &str = "Flow terminal-execution response";
pub(crate) const FLOW_DETAIL_RESPONSE: &str = "Flow execution-detail response";

// --- navigation and shell (subtask 15) ---
pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const TITLE: &str = "Workshop";
pub(crate) const FLOOR: &str = "Floor";
pub(crate) const STAGES: &str = "Stages";
pub(crate) const TASKS: &str = "Tasks";
pub(crate) const PUBLICATION: &str = "Publication";
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const TERRAIN: &str = "Terrain";
pub(crate) const ROOM_LOCKED: &str = "This room opens when you earn its Bill 03.";
pub(crate) const WORKSHOP_LOCKED: &str = "Workshop opens after you earn Bill 02s, Bill 02r and Bill 02c.";
pub(crate) const RESEARCHER_STAGES: &str = "Ask the Stages researcher";
pub(crate) const RESEARCHER_TASKS: &str = "Ask the Tasks researcher";
pub(crate) const RESEARCHER_PUBLICATION: &str = "Ask the Publication researcher";
pub(crate) const RESEARCHER_CONTEXT: &str = "Ask the Context researcher";
pub(crate) const RESEARCHER_TERRAIN: &str = "Ask the Terrain researcher";
pub(crate) const WORKSHOP_RESEARCHER_OFFER: &str = "Ask a Workshop researcher";

// --- floor (subtask 16) ---
pub(crate) const FLOOR_SUGGESTIONS: &str = "I want to…";
pub(crate) const FLOOR_TWEAKS: &str = "Proposed tweaks";
pub(crate) const FLOOR_DONE: &str = "Done";
pub(crate) const FLOOR_NO_SUGGESTIONS: &str = "No suggestions yet.";
pub(crate) const FLOOR_NO_TWEAKS: &str = "No proposed tweaks yet.";
pub(crate) const FLOOR_NO_FINISHED: &str = "No finished intents yet.";
pub(crate) const FLOOR_LOADING: &str = "Loading Workshop…";
pub(crate) const FLOOR_FAILED: &str = "Workshop could not be loaded.";
pub(crate) const FLOOR_START_FAILED: &str = "The intent could not be started.";
pub(crate) const FLOOR_START: &str = "Start";
pub(crate) const FLOOR_ACCEPT: &str = "Accept";
pub(crate) const FLOOR_NOT_NOW: &str = "Not now";
pub(crate) const FLOOR_TWEAK_UNAVAILABLE: &str = "Tweak decisions are not available yet.";
pub(crate) const FLOOR_NOT_NOW_FAILED: &str = "The tweak could not be dismissed.";
pub(crate) const FLOOR_BILLS: &str = "Your Bills →";
pub(crate) const FLOOR_START_INTENT: &str = "Start an intent";
pub(crate) const FLOOR_OBJECTIVE: &str = "What do you want to do?";
pub(crate) const FLOOR_RESEARCHERS: &str = "Call a researcher";
pub(crate) const FLOOR_EVIDENCE: &str = "Evidence";
pub(crate) const FLOOR_ATTRIBUTION: &str = "Suggested by";
pub(crate) const FLOOR_REVISION: &str = "Accepted work";
pub(crate) fn floor_revision(id: &str, revision: i64) -> String {
    format!("{id} · revision {revision}")
}

// --- flyovers (subtask 18) ---
pub(crate) const FLYOVER_SONYA: &str = "Sonya";
pub(crate) const FLYOVER_SONYA_ROLE: &str = "Your chief of staff across projects.";
pub(crate) const FLYOVER_OPEN_SONYA_PROJECT: &str = "Open her project";
pub(crate) const FLYOVER_OPEN_RESEARCHER_PROJECT: &str = "Open its project";
pub(crate) const FLYOVER_ACROSS_PROJECTS: &str = "Across your projects";
pub(crate) const FLYOVER_SUGGESTIONS: &str = "Suggested here";
pub(crate) const FLYOVER_TRY: &str = "Try it →";
pub(crate) const FLYOVER_GO: &str = "Go →";
pub(crate) const FLYOVER_SEND: &str = "Send";
pub(crate) const FLYOVER_SEND_UNAVAILABLE: &str = "The session is unavailable. Your message was not sent.";
pub(crate) const FLYOVER_HARNESS_OWNED: &str = "This session is controlled by the harness. Your message was not sent.";
pub(crate) const FLYOVER_CAN_USE: &str = "Can use";
pub(crate) const FLYOVER_RUNNING: &str = "Running now";
pub(crate) const FLYOVER_WEEK: &str = "This week";
pub(crate) const FLYOVER_ASK_SONYA: &str = "Ask Sonya…";
pub(crate) const FLYOVER_CLOSE: &str = "Close flyover";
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
pub(crate) const ROOM_INTENTS: &str = "Intents and trials";
pub(crate) const ROOM_NO_WORK: &str = "No accepted work yet.";
pub(crate) const ROOM_NO_INTENTS: &str = "No intents yet.";
pub(crate) const ROOM_ORIGIN: &str = "Originating trial";
pub(crate) const ROOM_OBSERVED: &str = "Observed";
pub(crate) const ROOM_PROJECTED: &str = "Projected";
pub(crate) const ROOM_COMPARISON: &str = "Comparison";
pub(crate) const ROOM_COMPARISON_SUPPORTS: &str = "Supports";
pub(crate) const ROOM_COMPARISON_DOES_NOT_SUPPORT: &str = "Does not support";
pub(crate) const EVIDENCE_TICKET: &str = "Ticket";
pub(crate) const EVIDENCE_TASK_JOB: &str = "Task job";
pub(crate) const EVIDENCE_SESSION: &str = "Session";
pub(crate) const ROOM_PAYLOAD_UNAVAILABLE: &str = "This revision cannot be displayed.";
pub(crate) const ROOM_STAGE_UNNAMED: &str = "Unnamed stage";
pub(crate) const ROOM_GATE_USER: &str = "Gate: user opens";
pub(crate) const ROOM_GATE_QUORUM: &str = "Gate: reviewer quorum";
pub(crate) const ROOM_SCHEDULE: &str = "Schedule";
pub(crate) const ROOM_PROVIDER: &str = "Provider";
pub(crate) const ROOM_DESTINATION: &str = "Destination";
pub(crate) const ROOM_INSTRUCTIONS: &str = "Instructions";
pub(crate) const ROOM_KNOWLEDGE: &str = "Knowledge";
pub(crate) const ROOM_MACHINE: &str = "Machine";
pub(crate) const ROOM_SCOPE_STAGES: &str = "Scope: stages";
pub(crate) const ROOM_SCOPE_TASKS: &str = "Scope: tasks";
pub(crate) const ROOM_SCOPE_BOTH: &str = "Scope: stages and tasks";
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
    format!("Applied stage definitions: {count}")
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
pub(crate) fn project_confirmation(project: &str, item: &str, revision: i64) -> String {
    format!("Add {item}, revision {revision}, to {project}?")
}

// --- refined surfaces (subtask 20) ---
pub(crate) const REFINED_GUIDANCE: &str = "Guidance";
pub(crate) const REFINED_CONTEXT: &str = "Refined Context";
pub(crate) const REFINED_TERRAIN: &str = "Refined Terrain";
pub(crate) const REFINED_LINKED_CONTEXT: &str = "Personal Context sets in this project";
pub(crate) const REFINED_PROJECT_SLOTS: &str = "Project context: slot values";
pub(crate) const REFINED_PERSONAL_VAULT: &str = "Personal vault (not project-scoped)";
pub(crate) const REFINED_TRUNCATED: &str = "The vault summary may be incomplete.";
pub(crate) const CONTEXT_PREVIEW_SCOPE: &str = "Read-only composition inputs for a project and Team. Sources are read separately; other runtime context is not shown.";
pub(crate) const CONTEXT_CHOOSE_TEAM: &str = "Choose a base Team";
pub(crate) const CONTEXT_TEAMS_UNAVAILABLE: &str = "Team catalog unavailable.";
pub(crate) const CONTEXT_NO_TEAMS: &str = "No Teams are available in the catalog.";
pub(crate) const CONTEXT_SELECTED_TEAM: &str = "Selected Team leader";
pub(crate) const CONTEXT_LEADER_BODY: &str = "Base leader instructions";
pub(crate) const CONTEXT_LEADER_UNAVAILABLE: &str = "Base leader instructions unavailable.";
pub(crate) const CONTEXT_SKILL_ORDER: &str = "Composed skill identifiers, in order";
pub(crate) const CONTEXT_SKILL_CONTENT_UNAVAILABLE: &str =
    "Stored custom skill content unavailable; built-in skill content is not exposed here.";
pub(crate) const CONTEXT_COMPOSITION_UNAVAILABLE: &str = "Skill composition is unavailable or incomplete.";
pub(crate) const CONTEXT_SELECTED_UNAVAILABLE: &str = "The selected Team is no longer in the catalog.";
pub(crate) const CONTEXT_LINKS_UNAVAILABLE: &str = "Linked Context is unavailable.";
pub(crate) const CONTEXT_REVISION_PAYLOAD: &str = "Recorded applied revision payload (not a skill-content read)";
pub(crate) const REFINED_REACHABILITY: &str = "Reachability unavailable";
pub(crate) const REFINED_ROOT_REMOTE: &str = "Root is not held on this machine";
pub(crate) const REFINED_ROOT_PLAINTEXT: &str = "Root held in plaintext";
pub(crate) const REFINED_ROOT_LOCKED: &str = "Root held, locked";
pub(crate) const REFINED_ROOT_UNLOCKED: &str = "Root held, unlocked";
pub(crate) const REFINED_ROOT_UNAVAILABLE: &str = "Root custody unavailable";
pub(crate) const REFINED_STAGES: &str = "Placed stages";
pub(crate) const REFINED_ACTIVE: &str = "Active execution";
pub(crate) const REFINED_ACTIVE_UNATTRIBUTED: &str = "Active executions without an available machine association";
pub(crate) const REFINED_CREDENTIALS_UNAVAILABLE: &str = "Machine credential custody unavailable";
pub(crate) const REFINED_PROJECT_CREDENTIALS: &str =
    "Project publication credentials (metadata only; machine custody unavailable)";
pub(crate) const REFINED_CREDENTIAL_PRESENT: &str = "Credential present";
pub(crate) const REFINED_CREDENTIAL_MISSING: &str = "Credential missing";
pub(crate) const REFINED_CREDENTIAL_NOT_REQUIRED: &str = "Credential not required";
pub(crate) const REFINED_OPEN_MACHINES: &str = "Open identity and machines settings";
pub(crate) const OPEN_REFINED_CONTEXT: &str = "Open Refined Context view →";
pub(crate) const OPEN_REFINED_TERRAIN: &str = "Open Refined Terrain view →";
pub(crate) fn refined_stage(ticket: &str, stage: u32) -> String {
    format!("{ticket} · stage {stage}")
}

// --- chat actions and celebration (subtask 19) ---
pub(crate) const CHAT_START: &str = "Start Workshop intent";
pub(crate) const CHAT_RUN: &str = "Run Workshop trial";
pub(crate) const CHAT_ACCEPT: &str = "Accept Workshop trial";
pub(crate) const CHAT_LINK: &str = "Link or copy Workshop work";
pub(crate) const CHAT_PATCH: &str = "Approve project fix";
pub(crate) const CHAT_EMPTY: &str = "No matching Workshop records.";
pub(crate) const CHAT_LOADING: &str = "Loading Workshop records…";
pub(crate) const CHAT_FAILED: &str = "Workshop action failed or the selected record is stale. Refresh and try again.";
pub(crate) const CHAT_CHOOSE_ROOM: &str = "Choose a room and enter an objective";
pub(crate) const CHAT_CHOOSE_TRIAL: &str = "Choose a trial";
pub(crate) const CHAT_CHOOSE_WORK: &str = "Choose work and a revision";
pub(crate) const CHAT_CHOOSE_ACCEPT: &str = "Accept as a new item or as a revision";
pub(crate) const CHAT_PATCH_CONFIRM: &str = "Approve this project fix?";

// --- room layouts ---
pub(crate) const ROOM_YOUR_STAGES: &str = "Your stages";
pub(crate) const ROOM_YOUR_TASKS: &str = "Your tasks";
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
pub(crate) const ROOM_TASK_NOT_ADOPTED: &str = "No applied task adoption is recorded.";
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
