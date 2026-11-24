use crate::labels::workshop as labels;

/// Sections currently implemented in Workshop Context.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Section {
    #[default]
    Overview,
    Sets,
    Schemas,
    Research,
    Docs,
    Gaps,
}

impl Section {
    /// Extend this list when another section is implemented.
    pub(super) const ALL: [Self; 6] = [
        Self::Overview,
        Self::Sets,
        Self::Schemas,
        Self::Research,
        Self::Docs,
        Self::Gaps,
    ];

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Overview => "workshop-context-overview",
            Self::Sets => "workshop-context-sets",
            Self::Schemas => "workshop-context-schemas",
            Self::Research => "workshop-context-research",
            Self::Docs => "workshop-context-docs",
            Self::Gaps => "workshop-context-gaps",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Overview => labels::CONTEXT_OVERVIEW,
            Self::Sets => labels::CONTEXT_SETS,
            Self::Schemas => labels::CONTEXT_SCHEMAS,
            Self::Research => labels::CONTEXT_RESEARCH,
            Self::Docs => labels::CONTEXT_DOCS,
            Self::Gaps => labels::CONTEXT_GAPS,
        }
    }
}
