use crate::labels::context as labels;

/// Sections currently implemented in Project Context.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Section {
    #[default]
    Overview,
    Docs,
    Planning,
    Bundles,
    Instructions,
}

impl Section {
    /// Extend this list when another section is implemented.
    pub(crate) const ALL: [Self; 5] = [
        Self::Overview,
        Self::Docs,
        Self::Planning,
        Self::Bundles,
        Self::Instructions,
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Overview => "project-context-overview",
            Self::Docs => "project-context-docs",
            Self::Planning => "project-context-planning",
            Self::Bundles => "project-context-bundles",
            Self::Instructions => "project-context-instructions",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Overview => labels::OVERVIEW,
            Self::Docs => labels::DOCS,
            Self::Planning => labels::PLANNING,
            Self::Bundles => labels::BUNDLES,
            Self::Instructions => labels::INSTRUCTIONS,
        }
    }
}
