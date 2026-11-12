use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use super::canvas::{
    ProjectCanvasDocument, ProjectCanvasKnowledge, ProjectCanvasKnowledgeErrorKind, ProjectCanvasKnowledgeStatus,
};
use crate::application_ui::labels::project as labels;
use crate::backend::knowledge_list_operation;
use crate::utils::error::YachError;

const DOCUMENT_LIMIT: usize = 100;

/// A document in the configured Knowledge vault, not a project-filtered result.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct KnowledgeDocumentSummary {
    pub(crate) backend_id: String,
    pub(crate) path: String,
    pub(crate) title: String,
    pub(crate) tags: Vec<String>,
    pub(crate) updated_at: Option<String>,
}

/// A bounded vault-wide list; `possibly_truncated` indicates the service limit was reached.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct KnowledgeSummary {
    pub(crate) documents: Vec<KnowledgeDocumentSummary>,
    pub(crate) possibly_truncated: bool,
}

/// Failure to dispatch or decode the Knowledge list, distinct from an empty list.
#[derive(Debug, Error)]
pub enum KnowledgeSummaryError {
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    OperationUnavailable,
    #[error(transparent)]
    Dispatch(YachError),
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    InvalidResponse(#[source] serde_json::Error),
}

impl From<Result<KnowledgeSummary, KnowledgeSummaryError>> for ProjectCanvasKnowledge {
    fn from(result: Result<KnowledgeSummary, KnowledgeSummaryError>) -> Self {
        match result {
            Ok(summary) => Self {
                status: ProjectCanvasKnowledgeStatus::Available,
                error_kind: None,
                possibly_truncated: summary.possibly_truncated,
                documents: summary
                    .documents
                    .into_iter()
                    .map(|document| ProjectCanvasDocument {
                        backend_id: document.backend_id,
                        path: document.path,
                        title: document.title,
                        tags: document.tags,
                        updated_at: document.updated_at,
                    })
                    .collect(),
            },
            Err(error) => Self {
                status: ProjectCanvasKnowledgeStatus::Unavailable,
                error_kind: Some(match error {
                    KnowledgeSummaryError::OperationUnavailable => {
                        ProjectCanvasKnowledgeErrorKind::OperationUnavailable
                    }
                    KnowledgeSummaryError::Dispatch(_) => ProjectCanvasKnowledgeErrorKind::Dispatch,
                    KnowledgeSummaryError::InvalidResponse(_) => ProjectCanvasKnowledgeErrorKind::InvalidResponse,
                }),
                documents: Vec::new(),
                possibly_truncated: false,
            },
        }
    }
}

/// Reads the configured vault through Kea's generated read-only bus operation.
pub(crate) async fn read_knowledge_summary(context: &BusRpcContext) -> Result<KnowledgeSummary, KnowledgeSummaryError> {
    let operation = knowledge_list_operation().ok_or(KnowledgeSummaryError::OperationUnavailable)?;
    let response = (operation.dispatch)(
        context.clone(),
        json!({"request": {"query": null, "filters": {}, "limit": DOCUMENT_LIMIT}}),
    )
    .await
    .map_err(KnowledgeSummaryError::Dispatch)?;
    let documents: Vec<KnowledgeDocumentSummary> =
        serde_json::from_value(response).map_err(KnowledgeSummaryError::InvalidResponse)?;
    Ok(KnowledgeSummary {
        possibly_truncated: documents.len() == DOCUMENT_LIMIT,
        documents,
    })
}

#[cfg(test)]
mod tests {
    use super::{KnowledgeDocumentSummary, KnowledgeSummary, KnowledgeSummaryError, ProjectCanvasKnowledge};

    #[test]
    fn canvas_knowledge_distinguishes_failure_from_empty_and_preserves_results() {
        let unavailable = ProjectCanvasKnowledge::from(Err(KnowledgeSummaryError::OperationUnavailable));
        let unavailable = serde_json::to_value(unavailable).unwrap();
        assert_eq!(unavailable["status"], "unavailable");
        assert_eq!(unavailable["error_kind"], "operation_unavailable");
        assert_eq!(unavailable["documents"], serde_json::json!([]));

        let empty = ProjectCanvasKnowledge::from(Ok(KnowledgeSummary {
            documents: Vec::new(),
            possibly_truncated: false,
        }));
        let empty = serde_json::to_value(empty).unwrap();
        assert_eq!(empty["status"], "available");
        assert_eq!(empty["documents"], serde_json::json!([]));

        let decode_error = serde_json::from_str::<Vec<String>>("{}").unwrap_err();
        let invalid = ProjectCanvasKnowledge::from(Err(KnowledgeSummaryError::InvalidResponse(decode_error)));
        assert_eq!(serde_json::to_value(invalid).unwrap()["error_kind"], "invalid_response");

        let available = ProjectCanvasKnowledge::from(Ok(KnowledgeSummary {
            documents: vec![KnowledgeDocumentSummary {
                backend_id: "vault".into(),
                path: "note.md".into(),
                title: "Note".into(),
                tags: vec!["tag".into()],
                updated_at: Some("date".into()),
            }],
            possibly_truncated: true,
        }));
        let available = serde_json::to_value(available).unwrap();
        assert_eq!(available["status"], "available");
        assert!(available["error_kind"].is_null());
        assert_eq!(available["possibly_truncated"], true);
        assert_eq!(available["documents"][0]["path"], "note.md");
        assert_eq!(available["documents"][0]["tags"][0], "tag");
    }
}
