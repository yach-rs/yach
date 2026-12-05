use crate::labels::documents as labels;

use super::types::{WorkbookEntry, WorkbookSchemaTemplate};

/// Built-in starting points are values, not automatically authored workbooks.
pub(super) fn templates() -> Vec<WorkbookSchemaTemplate> {
    [
        (
            labels::TEMPLATE_PLANNING,
            [
                ("requirements", labels::SLOT_REQUIREMENTS),
                ("context", labels::SLOT_CONTEXT),
                ("plan", labels::SLOT_PLAN),
            ],
        ),
        (
            labels::TEMPLATE_DESIGN,
            [
                ("requirements", labels::SLOT_REQUIREMENTS),
                ("design", labels::SLOT_DESIGN),
                ("decisions", labels::SLOT_DECISIONS),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, slots)| WorkbookSchemaTemplate {
        name: name.to_owned(),
        entries: slots
            .into_iter()
            .map(|(kind, description)| WorkbookEntry {
                kind: kind.to_owned(),
                enabled: true,
                description: description.to_owned(),
                repeats: false,
                marked: false,
            })
            .collect(),
    })
    .collect()
}
