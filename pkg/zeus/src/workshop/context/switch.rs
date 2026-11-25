use crate::labels::workshop as labels;

/// Sections currently implemented in Workshop Context.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Section {
    #[default]
    Docs,
    Sets,
    Schemas,
}

impl Section {
    /// Extend this list when another section is implemented.
    pub(super) const ALL: [Self; 3] = [Self::Docs, Self::Sets, Self::Schemas];

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Docs => "workshop-context-docs",
            Self::Sets => "workshop-context-sets",
            Self::Schemas => "workshop-context-schemas",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Docs => labels::CONTEXT_DOCS,
            Self::Sets => labels::CONTEXT_SETS,
            Self::Schemas => labels::CONTEXT_SCHEMAS,
        }
    }
}
