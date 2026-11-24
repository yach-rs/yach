use crate::settings::store::Workspace as BindingWorkspace;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Workspace {
    Welcome,
    Dashboard,
    Chat,
    Project,
    Ticket,
    Workshop,
    Terminal,
    Reports,
}

impl Workspace {
    /// The keybinding scope active while this workspace shows.
    pub(crate) fn binding(self) -> BindingWorkspace {
        match self {
            Self::Dashboard => BindingWorkspace::Dashboard,
            Self::Chat => BindingWorkspace::Chat,
            Self::Project => BindingWorkspace::Project,
            Self::Ticket => BindingWorkspace::Ticket,
            Self::Workshop => BindingWorkspace::Workshop,
            Self::Terminal => BindingWorkspace::Global,
            Self::Reports => BindingWorkspace::Global,
            Self::Welcome => BindingWorkspace::Global,
        }
    }
}
