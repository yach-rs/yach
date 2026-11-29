pub(crate) const PROVENANCE_DENIED: &str = "Publishing provenance was denied";
pub(crate) const SERVICE_UNAVAILABLE: &str = "Publishing service is unavailable";
pub(crate) const STORAGE: &str = "Publishing storage failed";
pub(crate) const OPERATION_UNCERTAIN: &str = "The publishing outcome is uncertain.";
pub(crate) const OPERATION_CANCELLED: &str = "Publishing was cancelled; remote changes may have occurred.";

pub(crate) fn item_summary(summary: hades::publishing::ItemSummary) -> &'static str {
    use hades::publishing::ItemSummary;

    match summary {
        ItemSummary::ServiceUnavailable => SERVICE_UNAVAILABLE,
        ItemSummary::StorageFailed => STORAGE,
        ItemSummary::ProvenanceDenied => PROVENANCE_DENIED,
        ItemSummary::Cancelled => OPERATION_CANCELLED,
        ItemSummary::Uncertain => OPERATION_UNCERTAIN,
    }
}
