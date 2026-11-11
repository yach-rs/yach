#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Workspace {
    Dashboard,
    Chat,
    Project,
    Ticket,
}
