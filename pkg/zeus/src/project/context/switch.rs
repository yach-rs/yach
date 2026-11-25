use crate::labels::context as labels;

/// Sections of Project Context, in display order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Section {
    #[default]
    Workbooks,
    Docs,
    Instructions,
}

impl Section {
    pub(crate) const ALL: [Self; 3] = [Self::Workbooks, Self::Docs, Self::Instructions];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Workbooks => "project-context-workbooks",
            Self::Docs => "project-context-docs",
            Self::Instructions => "project-context-instructions",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Workbooks => labels::WORKBOOKS,
            Self::Docs => labels::DOCS,
            Self::Instructions => labels::INSTRUCTIONS,
        }
    }
}
