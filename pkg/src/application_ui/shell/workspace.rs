use crate::application_runtime::Workspace as BindingWorkspace;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Workspace {
    Welcome,
    Dashboard,
    Chat,
    Project,
    Ticket,
    Terminal,
}

impl Workspace {
    /// The keybinding scope active while this workspace shows.
    pub(super) fn binding(self) -> BindingWorkspace {
        match self {
            Self::Dashboard => BindingWorkspace::Dashboard,
            Self::Chat => BindingWorkspace::Chat,
            Self::Project => BindingWorkspace::Project,
            Self::Ticket => BindingWorkspace::Ticket,
            Self::Terminal => BindingWorkspace::Global,
            Self::Welcome => BindingWorkspace::Global,
        }
    }
}
