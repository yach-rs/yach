use crate::labels::documents as labels;

use super::types::{BundleSchemaTemplate, BundleSlot};

/// Built-in starting points are values, not automatically authored schemas.
pub(super) fn templates() -> Vec<BundleSchemaTemplate> {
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
    .map(|(name, slots)| BundleSchemaTemplate {
        name: name.to_owned(),
        slots: slots
            .into_iter()
            .map(|(kind, description)| BundleSlot {
                kind: kind.to_owned(),
                enabled: true,
                description: description.to_owned(),
                repeats: false,
            })
            .collect(),
    })
    .collect()
}
