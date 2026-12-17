//! Session-scoped commands contributed by plugins.

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RuntimeCommand {
    pub id: String,
    pub label: String,
    pub slash: String,
    pub plugin_id: String,
    pub command_id: String,
}
