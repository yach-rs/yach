use hades::documents::{DocumentId, DocumentSnapshot, DocumentSummary, TicketDocument};

pub(super) struct Reader {
    pub(super) summary: DocumentSummary,
    pub(super) document: Option<TicketDocument>,
    pub(super) version: i64,
    pub(super) compare: Option<i64>,
    pub(super) snapshot: Option<DocumentSnapshot>,
    pub(super) comparison: Option<DocumentSnapshot>,
    pub(super) failed: bool,
    pub(super) generation: u64,
}

impl Reader {
    pub(super) fn new(summary: DocumentSummary) -> Self {
        Self {
            version: summary.current_version,
            summary,
            document: None,
            compare: None,
            snapshot: None,
            comparison: None,
            failed: false,
            generation: 0,
        }
    }

    pub(super) fn id(&self) -> DocumentId {
        self.summary.document_id
    }
}
