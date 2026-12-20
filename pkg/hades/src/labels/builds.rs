pub(crate) const INVALID_NAME: &str = "Enter a build name of at most 200 bytes.";
pub(crate) const INVALID_STEPS: &str = "A build must have between 1 and 64 steps.";
pub(crate) const INVALID_COMMAND: &str = "Each build step needs a command.";
pub(crate) const INVALID_INTERPRETER: &str = "Each interpreter must be nonempty and at most 64 bytes.";
pub(crate) const INVALID_CWD: &str =
    "Use an absolute or workspace-relative build step directory, at most 512 bytes and without `..`.";
pub(crate) const INPUT_TOO_LARGE: &str = "The build steps exceed the 64 KiB input limit.";
pub(crate) const GRANT_NOT_PINNED: &str = "This phase has no linked phase-set provenance.";
pub(crate) const GRANT_SET_NOT_LINKED: &str = "The phase set is not linked to this project.";
pub(crate) const GRANT_AMBIGUOUS_PHASE: &str = "The phase set contains more than one phase with this identity.";
pub(crate) const GRANT_PHASE_NOT_IN_SET: &str = "The phase is not in the linked phase set.";
pub(crate) const GRANT_BUILD_UNAVAILABLE: &str = "The build is not available to this project.";
pub(crate) const GRANT_MISSING: &str = "The build has not been approved for this phase.";
pub(crate) const GRANT_LOOKUP_FAILED: &str = "Could not resolve build authorization facts.";
pub(crate) const NO_RUN_CONTEXT: &str = "This ticket has no running phase for a build.";
pub(crate) const WORKSPACE_UNREACHABLE: &str = "The phase workspace cannot be reached.";
pub(crate) const PHASE_CHANGED: &str = "The phase changed before the build could start.";
pub(crate) const CLAIM_UNAVAILABLE: &str = "The build claim could not be resolved.";
pub(crate) const BUILD_REMOTE_USER_WORKSPACE: &str = "A user project folder cannot be built on another machine.";
pub(crate) const BUILD_TARGET_NOT_AUTHORIZED: &str = "The target machine is not authorized for builds.";
pub(crate) const BUILD_TARGET_UNKNOWN: &str = "The target machine is unknown.";
pub(crate) const BUILD_DEFAULT_NOT_PERMITTED: &str = "That build default is not permitted.";
pub(crate) const BUILD_CANCEL_UNCONFIRMED: &str = "Build cancellation could not be confirmed.";
pub(crate) const BUILD_RUN_UNRESOLVED: &str = "An earlier remote build has an unknown outcome.";
pub(crate) const BUILD_CLIENT_UNSUPPORTED: &str = "This client does not support remote builds.";
pub(crate) const INVALID_REMOTE_BUILD_CONTEXT: &str = "The remote build context is invalid.";
pub(crate) const INVALID_BUILD_ANSWERS: &str =
    "The answers do not match the build's current questions or contain invalid text.";
pub(crate) const UNSUPPORTED_BUILD_PARAMETERS: &str = "Build placeholders require a Bourne-compatible shell.";

pub(crate) fn missing_build_answers(questions: &[String]) -> String {
    format!("Supply answers for: {}", questions.join("; "))
}
pub(crate) const ATTRIBUTION_DENIED: &str = "The caller could not be verified as working in the current phase.";
pub(crate) const INVALID_TAG: &str = "A tag must contain 1–64 characters and no control characters.";
pub(crate) const TOO_MANY_TAGS: &str = "A ticket cannot have more than 32 tags.";
pub(crate) const PHASE_REMOTE: &str = "This phase runs on another machine; its agent can run builds there.";
pub(crate) const REMOTE_TRANSPORT_FAILED: &str = "The other machine couldn't be reached for this build.";
pub(crate) const INVALID_LOG_DIR: &str = "The build logs folder can't contain a NUL character.";
pub(crate) const BRANCH_DIRTY: &str =
    "The project folder has uncommitted changes. Commit or stash them first; Yach won't move or discard them.";
pub(crate) const BRANCH_PROTECTED: &str = "The checked-out branch and the base branch can't be deleted.";
pub(crate) const BRANCH_NOT_FOUND: &str = "That branch no longer exists in the project folder.";
pub(crate) const BRANCH_EXISTS: &str = "A branch with that name already exists.";
pub(crate) const BRANCH_NAME_INVALID: &str = "That isn't a valid branch name.";
pub(crate) const BRANCH_OPERATION_FAILED: &str = "The branch action couldn't be completed.";
pub(crate) const BUILD_SELECTOR_INVALID: &str = "Provide exactly one of buildId or buildName.";
pub(crate) const BUILD_NAME_AMBIGUOUS: &str =
    "More than one authorized build has that name. Choose a buildId from the matches.";
pub(crate) const NEXT_PHASE_FENCED_BY_MERGE_BACK: &str =
    "Resolve the previous phase's merge-back before continuing or closing the ticket.";
pub(crate) const TAKEOFF_BRANCH_MISSING: &str = "The selected takeoff branch no longer exists.";
pub(crate) const DESTINATION_BRANCH_MISSING: &str = "The selected destination branch no longer exists.";
pub(crate) const DESTINATION_PINNED: &str = "The destination cannot be changed after its worktree is reserved.";
pub(crate) const MERGE_BACK_RESULT_MISSING: &str = "The merge-back result file is missing.";
pub(crate) const MERGE_BACK_RESULT_INVALID: &str = "The merge-back result file is invalid.";
pub(crate) const MERGE_BACK_ATTEMPT_STALE: &str = "The merge-back attempt is no longer current.";
pub(crate) const MERGE_BACK_OBJECT_MISSING: &str = "A required merge-back object is missing.";
pub(crate) const DESTINATION_TIP_MOVED: &str = "The destination branch moved during merge-back.";
pub(crate) const PHASE_REF_OID_MISMATCH: &str = "The phase reference no longer matches its recorded commit.";
pub(crate) const MERGE_BACK_NOT_FAILED: &str = "Only a failed merge-back attempt can be rerun.";
pub(crate) const COMMIT_MESSAGE_FENCED: &str = "The commit message can no longer be updated for this execution.";

pub(crate) const OMISSION_DIRECTORY_ENTRY_UNREADABLE: &str = "directory entry unreadable";
pub(crate) const OMISSION_DIRECTORY_UNREADABLE: &str = "directory unreadable";
pub(crate) const OMISSION_LINK_ESCAPES_OR_CYCLIC: &str = "link escapes workspace or is cyclic";
pub(crate) const OMISSION_UNREPRESENTABLE_NAME: &str = "unrepresentable name";
pub(crate) const OMISSION_METADATA_UNREADABLE: &str = "metadata unreadable";
pub(crate) const OMISSION_FILE_UNREADABLE: &str = "file unreadable";
pub(crate) const OMISSION_SPECIAL_FILE: &str = "special file";
pub(crate) const OMISSION_UNREPRESENTABLE_LINK_TARGET: &str = "unrepresentable link target";
pub(crate) const OMISSION_LINK_UNREADABLE_OR_VANISHED: &str = "link unreadable or vanished";
pub(crate) const OMISSION_MOUNT_BOUNDARY: &str = "mount boundary";
pub(crate) const OMISSION_ENTRY_UNREADABLE_OR_VANISHED: &str = "entry unreadable or vanished";
pub(crate) const OMISSION_FILE_CHANGED_WHILE_READ: &str = "file changed while read";
pub(crate) const OMISSION_PARENT_OMITTED: &str = "parent omitted";
pub(crate) const OMISSION_CHANGED_WHILE_READ: &str = "changed while read";
pub(crate) const OMISSION_UNREADABLE: &str = "unreadable";
pub(crate) const OMISSION_UNSAFE_LINK: &str = "unsafe link";
pub(crate) const OMISSION_LINK_CREATION_FAILED: &str = "link creation failed";
