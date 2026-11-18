//! Names Yach gives the Discuss and provider sessions it starts.
//!
//! A session working on a ticket stage is `project | ticket | step`; a session an agent owns
//! leads with the agent, as in `Sonya | yach`.

const SEPARATOR: &str = " | ";

/// Sonya's name as the leading part of her sessions.
pub(crate) const SONYA: &str = "Sonya";
/// Scope of Sonya's onboarding session.
pub(crate) const WELCOME: &str = "Welcome Aboard";
/// Default name of a Just do it ticket's single stage.
pub(crate) const PERFORM: &str = "perform";
/// Default name of a ticket's publication.
pub(crate) const PUBLISH: &str = "publish";

/// Default name of an unnamed stage; a stable identifier in the code face, like a job name.
pub(crate) fn stage(number: u32) -> String {
    format!("stage-{number}")
}

/// `project | ticket | step` for a session working on one ticket stage.
pub(crate) fn ticket_step(project: &str, ticket: &str, step: &str) -> String {
    [project, ticket, step].join(SEPARATOR)
}

/// `agent | scope…` for a session a named agent owns.
pub(crate) fn agent(agent: &str, scope: &[&str]) -> String {
    std::iter::once(agent)
        .chain(scope.iter().copied())
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::{SONYA, WELCOME, agent};

    #[test]
    fn agent_sessions_lead_with_the_agent() {
        assert_eq!(agent(SONYA, &[WELCOME]), "Sonya | Welcome Aboard");
        assert_eq!(agent(SONYA, &["yach"]), "Sonya | yach");
        assert_eq!(
            agent("reviewer", &["yach", "Tidy the README", "perform"]),
            "reviewer | yach | Tidy the README | perform"
        );
    }
}
