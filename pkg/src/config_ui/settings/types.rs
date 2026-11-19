use crate::application_ui::labels::identity as identity_labels;
use crate::application_ui::labels::settings as labels;

pub(crate) type AreaView = gpui::AnyView;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Area {
    Desktop,
    Flow,
    Appearance,
    Knowledge,
    Discuss,
    Accounts,
    Identity,
    Terminal,
}

// Mounted composition is Flow, Desktop, Terminal, Knowledge, Discuss, Accounts, Appearance, Identity.
// ORDER, per-area arrays, and mounting grow together; existing indices are never reshuffled.

impl Area {
    /// Stable array position for per-area view state.
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Desktop => 0,
            Self::Flow => 1,
            Self::Appearance => 2,
            Self::Knowledge => 3,
            Self::Discuss => 4,
            Self::Accounts => 5,
            Self::Identity => 6,
            Self::Terminal => 7,
        }
    }

    /// Non-translatable element identity, separate from its display label.
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Desktop => "settings-area-desktop",
            Self::Flow => "settings-area-flow",
            Self::Appearance => "settings-area-appearance",
            Self::Knowledge => "settings-area-knowledge",
            Self::Discuss => "settings-area-discuss",
            Self::Accounts => "settings-area-accounts",
            Self::Identity => "settings-area-identity",
            Self::Terminal => "settings-area-terminal",
        }
    }

    /// Non-translatable identity for the local jump control.
    pub(super) const fn jump_id(self) -> &'static str {
        match self {
            Self::Desktop => "settings-jump-desktop",
            Self::Flow => "settings-jump-flow",
            Self::Appearance => "settings-jump-appearance",
            Self::Knowledge => "settings-jump-knowledge",
            Self::Discuss => "settings-jump-discuss",
            Self::Accounts => "settings-jump-accounts",
            Self::Identity => "settings-jump-identity",
            Self::Terminal => "settings-jump-terminal",
        }
    }

    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Desktop => labels::DESKTOP,
            Self::Flow => labels::FLOW,
            Self::Appearance => labels::APPEARANCE,
            Self::Knowledge => labels::KNOWLEDGE,
            Self::Discuss => labels::DISCUSS,
            Self::Accounts => labels::ACCOUNTS,
            Self::Identity => identity_labels::AREA_TITLE,
            Self::Terminal => labels::TERMINAL_TITLE,
        }
    }
}
