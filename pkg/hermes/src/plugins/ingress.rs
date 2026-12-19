//! Exact raw-submission matching for plugin command capture.

use super::projection::{ClaimWinner, PluginCommand};

/// Matches only a bare slash command; callers must pass the untrimmed submission.
pub(crate) fn match_capture<'a>(
    commands: &'a [PluginCommand],
    winners: &[ClaimWinner],
    raw_text: &str,
    has_attachments: bool,
) -> Option<&'a PluginCommand> {
    let text = raw_text.trim_end();
    let name = text.strip_prefix('/')?;
    if has_attachments || name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }

    if let Some(winner) = winners.iter().find(|winner| winner.harness_command == name) {
        return commands
            .iter()
            .find(|command| command.plugin_id == winner.plugin_id && command.command.id == winner.command_id);
    }

    commands
        .iter()
        .find(|command| command.command.slash == text)
}

#[cfg(test)]
mod tests {
    use super::match_capture;
    use crate::plugins::{ClaimWinner, CommandDescriptor, PluginCommand};

    fn command(plugin: &str, id: &str, slash: &str) -> PluginCommand {
        PluginCommand {
            plugin_id: plugin.into(),
            command: CommandDescriptor {
                id: id.into(),
                label: id.into(),
                slash: slash.into(),
                choice: None,
                icon_color: None,
            },
        }
    }

    #[test]
    fn matches_only_bare_commands_without_attachments() {
        let commands = [command("plugin", "change", "/change")];
        for text in ["/change", "/change ", "/change\n", "/change\t\n"] {
            assert_eq!(match_capture(&commands, &[], text, false), Some(&commands[0]));
        }
        for text in [
            " /change",
            "/change arg",
            "/change extra",
            "/changed",
            "",
            "/",
            " /",
            "/change\nextra",
        ] {
            assert_eq!(match_capture(&commands, &[], text, false), None, "{text:?}");
        }
        assert_eq!(match_capture(&commands, &[], "/change", true), None);
    }

    #[test]
    fn won_identity_uses_typed_winner_not_slash_or_list_order() {
        let commands = [
            command("lower", "lower-command", "/change"),
            command("higher", "winner-command", "/other"),
        ];
        let winners = [ClaimWinner {
            harness_command: "change".into(),
            plugin_id: "higher".into(),
            command_id: "winner-command".into(),
        }];
        assert_eq!(match_capture(&commands, &winners, "/change", false), Some(&commands[1]));
        assert_eq!(match_capture(&commands[..1], &winners, "/change", false), None);
        assert_eq!(match_capture(&commands, &winners, "/other", false), Some(&commands[1]));
    }

    #[test]
    fn unclaimed_slash_uses_first_plugin_command() {
        let commands = [command("first", "one", "/own"), command("second", "two", "/own")];
        assert_eq!(match_capture(&commands, &[], "/own", false), Some(&commands[0]));
    }
}
