use crate::project::SessionMessageSource;

pub(crate) const INVALID_STORED_TASK_ID: &str = "Project storage contains an invalid task identifier.";

pub(crate) const DIRECT_BRIEF_SELF: &str = "A colleague cannot send a direct brief to itself.";
pub(crate) const HELLO_WORLD_TITLE: &str = "Hello World";
pub(crate) const HELLO_WORLD_TICKET_INVALID: &str =
    "The Hello World ticket is not an active Just do it in the first-touch project.";
pub(crate) const DIRECT_BRIEF_CAPACITY: &str = "This colleague has too many pending direct briefs.";
pub(crate) const DIRECT_BRIEF_TOO_LONG: &str = "This direct brief exceeds the text length limit.";
pub(crate) const STANDARD_DEBATE_FORBIDDEN: &str = "Standard debate nodes are not permitted in Yach flows";

/// Prefixes agent text with its verified host-side source.
pub(crate) fn session_message_text(agent: &str, source: &SessionMessageSource, text: &str) -> String {
    match source {
        SessionMessageSource::Ticket { ticket_title } => {
            format!("[Message from {agent} · ticket \"{ticket_title}\"]\n{text}")
        }
        SessionMessageSource::ProjectSonya => format!("[Message from {agent} · project Sonya]\n{text}"),
        SessionMessageSource::WorkshopColleague => format!("[Message from {agent} · Workshop]\n{text}"),
    }
}

pub(crate) const INVALID_VAULT_ROOT: &str = "The vault root must resolve inside the project directory.";
pub(crate) const INVALID_BROADCAST_SELECTOR: &str = "broadcast selector requires non-empty domain and variant strings";
pub(crate) const INVALID_CONTEXT_PATH: &str = "The selected path must be relative to and inside the project directory.";
pub(crate) const RECEIVED_REVIEW_INVALID: &str = "The received review is invalid or has an unsupported version.";
pub(crate) const RECEIVED_REVIEW_RETRY_NOT_NEEDED: &str = "This received review registration does not need a retry.";
pub(crate) const RECEIVED_REVIEW_ENCODING: &str = "The received review could not be encoded or decoded.";
pub(crate) const CONTEXT_UNAVAILABLE: &str = "The selected project document is unavailable.";
pub(crate) const REPOSITORY_TEXT_OVERSIZED: &str = "The selected repository file exceeds the text size limit.";
pub(crate) const INVALID_FRONTMATTER: &str = "The document frontmatter could not be read.";
pub(crate) const AGENT_PROJECT_HAS_NO_VAULT: &str = "Built-in agent projects have no project vault.";
pub(crate) const GAP_VAULT_MISSING: &str = "The project vault is unavailable.";
pub(crate) const PROMOTION_SAME_VAULT: &str = "Choose a different destination vault.";
pub(crate) const PROMOTION_KNOWLEDGE: &str = "The vault note could not be promoted.";
pub(crate) const WORKBOOK_NOT_FOUND: &str = "The workbook no longer exists.";
pub(crate) const WORKBOOK_NAME_REQUIRED: &str = "A workbook needs a name.";
pub(crate) const WORKBOOK_DOC_OUTSIDE_VAULTS: &str = "Docs must be files inside a vault Yach knows.";
pub(crate) const WORKBOOK_EXEMPLAR_OUTSIDE_REPO: &str = "Exemplars must be files inside the project's repository.";
pub(crate) const DIAGRAM_EMPTY_NODE_ID: &str = "Graph node ids must not be empty.";
pub(crate) const DIAGRAM_DUPLICATE_NODE: &str = "Graph node ids must be unique.";
pub(crate) const DIAGRAM_DUPLICATE_EDGE: &str = "Graph edges must be unique.";
pub(crate) const DIAGRAM_UNKNOWN_ENDPOINT: &str = "Graph edge references an unknown node:";
pub(crate) const DIAGRAM_EMPTY_GRAPH: &str = "A graph must contain nodes.";
pub(crate) const DIAGRAM_DIRECTION: &str = "Graph direction must be left_to_right or top_to_bottom.";
pub(crate) const DRAWING_DIMENSIONS: &str = "Drawing dimensions must be positive and finite.";
pub(crate) const DRAWING_COORDINATES: &str = "Drawing coordinates must be finite.";
pub(crate) const DRAWING_EMPTY_TEXT: &str = "Drawing text must not be empty.";
pub(crate) const MERGE_BACK_STALE_ATTEMPT: &str = "The merge-back result belongs to a stale attempt";
pub(crate) const COMMIT_IDENTITY_MISSING: &str =
    "Landing needs your Git identity: set user.name and user.email in the project's Git config";
pub(crate) const COMMIT_SIGNING_FAILED: &str = "The landing commit could not be signed; nothing was landed";
pub(crate) const MERGE_BACK_RESULT_MISSING: &str = "The merge-back result is missing";
pub(crate) const MERGE_BACK_RESULT_INVALID: &str = "The merge-back result is invalid";
pub(crate) const MERGE_BACK_OBJECT_MISSING: &str = "The merge-back commit is missing";
pub(crate) const MERGE_BACK_DESTINATION_MOVED: &str = "The merge-back destination has moved";
pub(crate) const MERGE_BACK_OVERRIDE_MISSING: &str = "The selected merge-back destination branch does not exist";
pub(crate) const MERGE_BACK_DESTINATION_PINNED: &str = "The merge-back destination is already pinned";
pub(crate) const MERGE_BACK_DESTINATION_MISSING: &str = "No merge-back destination branch is available";
pub(crate) const MERGE_BACK_CHECKOUT_INCOMPLETE: &str = "The merge-back worktree checkout is incomplete";

#[cfg(test)]
mod tests {
    use super::{SessionMessageSource, session_message_text};

    #[test]
    fn session_message_labels_include_the_source_and_text() {
        assert_eq!(
            session_message_text(
                "Builder",
                &SessionMessageSource::Ticket {
                    ticket_title: "Fix".into()
                },
                "Hello"
            ),
            "[Message from Builder · ticket \"Fix\"]\nHello"
        );
        assert_eq!(
            session_message_text("Sonya", &SessionMessageSource::ProjectSonya, "Hello"),
            "[Message from Sonya · project Sonya]\nHello"
        );
    }
}
pub const INVALID_TASK_TRIGGER: &str = "Choose exactly one valid routine trigger.";
pub(crate) const ARCHIVE_UNAVAILABLE: &str = "Only projects with no work in flight can be archived.";
pub(crate) const PROJECT_ARCHIVED: &str = "This project is archived on this machine.";
pub(crate) const REMOTE_BUILD_REFUSED: &str = "The remote build was refused.";
pub(crate) const ROUTINE_SOURCE_DISCOVERY_REFUSED: &str = "Routine source discovery was refused.";
pub(crate) const REMOTE_BUILD_INVALID: &str = "The remote build request or its recorded data is invalid.";
pub(crate) const REMOTE_BUILD_JOURNAL: &str = "The remote build journal could not be accessed.";
