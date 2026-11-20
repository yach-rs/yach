use crate::application_runtime::Workspace as BindingWorkspace;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Workspace {
    Welcome,
    Dashboard,
    Chat,
    Project,
    Ticket,
    Workshop,
    Myself,
    Terminal,
    Reports,
}

impl Workspace {
    /// The keybinding scope active while this workspace shows.
    pub(super) fn binding(self) -> BindingWorkspace {
        match self {
            Self::Dashboard => BindingWorkspace::Dashboard,
            Self::Chat => BindingWorkspace::Chat,
            Self::Project => BindingWorkspace::Project,
            Self::Ticket => BindingWorkspace::Ticket,
            Self::Workshop => BindingWorkspace::Workshop,
            Self::Terminal => BindingWorkspace::Global,
            Self::Myself => BindingWorkspace::Global,
            Self::Reports => BindingWorkspace::Global,
            Self::Welcome => BindingWorkspace::Global,
        }
    }
}
