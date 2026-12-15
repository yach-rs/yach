//! Shared, literal-preserving interpolation for saved responses.

use crate::project::{Project, ProjectMachineKind};
use crate::ticket::{Ticket, TicketState};

/// The available ticket and project facts for a response.
#[derive(Default)]
pub struct ResponseContext<'a> {
    pub ticket: Option<&'a Ticket>,
    pub project: Option<&'a Project>,
}

impl ResponseContext<'_> {
    fn resolve(&self, key: &str) -> Option<String> {
        let (scope, field) = key.split_once('.')?;
        match scope {
            "ticket" => {
                let ticket = self.ticket?;
                match field {
                    "id" => Some(ticket.id.0.clone()),
                    "name" => Some(ticket.title.clone()),
                    "projectId" => Some(ticket.project_id.0.clone()),
                    "tags" => Some(ticket.tags.join(", ")),
                    "state" => Some(
                        match ticket.state {
                            TicketState::Active => "active",
                            TicketState::Closed { .. } => "closed",
                            TicketState::Cancelling { .. } => "cancelling",
                        }
                        .to_owned(),
                    ),
                    "currentStage" => Some(ticket.current_stage.to_string()),
                    "closedAt" => ticket.closed_at.map(|value| value.to_string()),
                    _ => None,
                }
            }
            "project" => {
                let project = self.project?;
                match field {
                    "id" => Some(project.id.clone()),
                    "name" => Some(project.name.clone()),
                    "createdAt" => Some(project.created_at.to_string()),
                    "machineKind" => Some(
                        match project.machine_kind {
                            ProjectMachineKind::UserRepository => "UserRepository",
                            ProjectMachineKind::YachAgent => "YachAgent",
                        }
                        .to_owned(),
                    ),
                    "buildLogDir" => project.build_log_dir.clone(),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Expands known fields and preserves unknown or malformed spans verbatim.
pub fn expand(template: &str, context: &ResponseContext<'_>) -> String {
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find("}}") else {
            result.push_str(rest);
            return result;
        };
        let span = &rest[..end + 2];
        let key = &rest[2..end];
        if let Some(value) = context.resolve(key.trim()) {
            result.push_str(&value);
        } else {
            result.push_str(span);
        }
        rest = &rest[end + 2..];
    }
    result.push_str(rest);
    result
}

/// Joins an already-rendered response and a verbatim instruction without blank turns.
pub(crate) fn compose_first_turn(response: Option<&str>, instruction: Option<&str>) -> Option<String> {
    let response = response.filter(|value| !value.trim().is_empty());
    let instruction = instruction.filter(|value| !value.trim().is_empty());
    match (response, instruction) {
        (Some(response), Some(instruction)) => Some([response, instruction].join("\n\n")),
        (Some(value), None) | (None, Some(value)) => Some(value.to_owned()),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::project::{Project, ProjectMachineKind};
    use crate::ticket::{CloseReason, ProjectId, Ticket, TicketId, TicketState};
    use uuid::Uuid;

    use super::{ResponseContext, compose_first_turn, expand};

    fn ticket() -> Ticket {
        Ticket {
            creation_key: None,
            just_do_it: false,
            id: TicketId("t1".into()),
            project_id: ProjectId("p1".into()),
            title: "Title".into(),
            work_instruction: Some("secret instruction".into()),
            tags: vec!["second".into(), "first".into()],
            state: TicketState::Active,
            current_stage: 3,
            entries: vec![],
            closed_at: None,
        }
    }

    fn project() -> Project {
        Project {
            id: "p1".into(),
            name: "Project".into(),
            local_binding: None,
            created_at: 123,
            machine_kind: ProjectMachineKind::UserRepository,
            build_log_dir: Some("logs".into()),
            archived: false,
        }
    }

    #[test]
    fn expands_all_fields_in_their_existing_representations() {
        let mut ticket = ticket();
        ticket.state = TicketState::Closed {
            reason: CloseReason::Completed,
        };
        ticket.closed_at = Some(456);
        let project = project();
        let context = ResponseContext {
            ticket: Some(&ticket),
            project: Some(&project),
        };
        assert_eq!(
            expand(
                "{{ticket.id}}|{{ ticket.name }}|{{ticket.projectId}}|{{ticket.tags}}|{{ticket.state}}|{{ticket.currentStage}}|{{ticket.closedAt}}|{{project.id}}|{{project.name}}|{{project.createdAt}}|{{project.machineKind}}|{{project.buildLogDir}}",
                &context
            ),
            "t1|Title|p1|second, first|closed|3|456|p1|Project|123|UserRepository|logs"
        );
    }

    #[test]
    fn variants_and_empty_tags_render_correctly() {
        let mut ticket = ticket();
        let mut project = project();
        ticket.tags.clear();
        project.machine_kind = ProjectMachineKind::YachAgent;
        assert_eq!(
            expand(
                "{{ticket.tags}}/{{ticket.state}}/{{project.machineKind}}",
                &ResponseContext {
                    ticket: Some(&ticket),
                    project: Some(&project)
                }
            ),
            "/active/YachAgent"
        );
        ticket.state = TicketState::Cancelling {
            request_id: Uuid::nil(),
        };
        assert_eq!(
            expand(
                "{{ticket.state}}",
                &ResponseContext {
                    ticket: Some(&ticket),
                    project: None
                }
            ),
            "cancelling"
        );
    }

    #[test]
    fn preserves_unknown_unavailable_and_malformed_spans() {
        let ticket = ticket();
        let mut project = project();
        project.build_log_dir = None;
        let context = ResponseContext {
            ticket: Some(&ticket),
            project: Some(&project),
        };
        let input = "{{ticket.closedAt}} {{project.buildLogDir}} {{ticket.workInstruction}} {{ticket.entries}} {{ticket.Name}} {{ticket.name.extra}} {{ ticket .name }} {{}} {{ unclosed";
        assert_eq!(expand(input, &context), input);
        assert_eq!(expand("plain text", &context), "plain text");
        assert_eq!(expand("{{ {{ticket.name}}", &context), "{{ {{ticket.name}}");
    }

    #[test]
    fn missing_context_preserves_only_its_own_fields() {
        let project = project();
        let input = "{{ticket.name}} {{project.name}}";
        assert_eq!(
            expand(
                input,
                &ResponseContext {
                    ticket: None,
                    project: Some(&project)
                }
            ),
            "{{ticket.name}} Project"
        );
        assert_eq!(expand(input, &ResponseContext::default()), input);
        let ticket = ticket();
        assert_eq!(
            expand(
                input,
                &ResponseContext {
                    ticket: Some(&ticket),
                    project: None
                }
            ),
            "Title {{project.name}}"
        );
    }

    #[test]
    fn composition_guards_blanks_and_keeps_instruction_verbatim() {
        assert_eq!(
            compose_first_turn(Some("response"), Some("  {{ticket.name}}  ")),
            Some("response\n\n  {{ticket.name}}  ".into())
        );
        assert_eq!(
            compose_first_turn(Some("response"), Some("  ")),
            Some("response".into())
        );
        assert_eq!(
            compose_first_turn(Some(""), Some(" instruction ")),
            Some(" instruction ".into())
        );
        assert_eq!(compose_first_turn(None, None), None);
        assert_eq!(compose_first_turn(Some(" \n"), Some("\t")), None);
        let mut ticket = ticket();
        ticket.tags.clear();
        let rendered = expand(
            "{{ticket.tags}}",
            &ResponseContext {
                ticket: Some(&ticket),
                project: None,
            },
        );
        assert_eq!(compose_first_turn(Some(&rendered), Some("\n")), None);
    }
}
