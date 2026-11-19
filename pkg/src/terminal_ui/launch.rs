use crate::application_runtime::TerminalSettings;

/// Operating system used to resolve the child shell invocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HostOs {
    Unix,
    Windows,
}

impl HostOs {
    /// Returns the host operating system.
    pub(super) fn current() -> Self {
        if cfg!(windows) { Self::Windows } else { Self::Unix }
    }
}

/// A program and its individual arguments for the terminal's PTY.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct LaunchCommand {
    pub(super) program: String,
    pub(super) args: Vec<String>,
}

/// Resolves the shell and optional in-shell command without accessing the environment.
pub(super) fn resolve_launch(settings: &TerminalSettings, host: HostOs, shell_env: Option<&str>) -> LaunchCommand {
    let saved_shell = settings.shell.trim();
    let shell = if saved_shell.is_empty() {
        default_shell(host, shell_env)
    } else {
        saved_shell.to_owned()
    };
    let command = settings.initial_command.trim();

    if command.is_empty() {
        return LaunchCommand {
            program: quote_windows_program(shell, host),
            args: Vec::new(),
        };
    }

    match host {
        HostOs::Unix => unix_command(shell, command),
        HostOs::Windows => windows_command(shell, command),
    }
}

fn default_shell(host: HostOs, shell_env: Option<&str>) -> String {
    match host {
        HostOs::Unix => shell_env
            .map(str::trim)
            .filter(|shell| !shell.is_empty())
            .unwrap_or("/bin/sh")
            .to_owned(),
        HostOs::Windows => "powershell.exe".to_owned(),
    }
}

fn unix_command(shell: String, command: &str) -> LaunchCommand {
    LaunchCommand {
        program: "/bin/sh".to_owned(),
        args: vec![
            "-c".to_owned(),
            "\"$0\" -i -c \"$1\"; exec \"$0\"".to_owned(),
            shell,
            command.to_owned(),
        ],
    }
}

fn windows_command(shell: String, command: &str) -> LaunchCommand {
    let stem = shell
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&shell)
        .rsplit_once('.')
        .map_or_else(|| shell.rsplit(['\\', '/']).next().unwrap_or(&shell), |(stem, _)| stem);
    let (args, program) = if stem.eq_ignore_ascii_case("powershell") || stem.eq_ignore_ascii_case("pwsh") {
        (
            vec!["-NoExit".to_owned(), "-Command".to_owned(), command.to_owned()],
            shell,
        )
    } else if stem.eq_ignore_ascii_case("cmd") {
        (vec!["/K".to_owned(), command.to_owned()], shell)
    } else {
        let mut escaped = String::with_capacity(command.len() + 2);
        escaped.push('"');
        escaped.push_str(&command.replace('"', "\\\""));
        escaped.push('"');
        (vec!["-c".to_owned(), escaped], shell)
    };
    LaunchCommand {
        program: quote_windows_program(program, HostOs::Windows),
        args,
    }
}

fn quote_windows_program(program: String, host: HostOs) -> String {
    if host == HostOs::Windows && program.chars().any(char::is_whitespace) {
        ["\"", &program, "\""].concat()
    } else {
        program
    }
}

#[cfg(test)]
mod tests {
    use crate::application_runtime::TerminalSettings;

    use super::{HostOs, LaunchCommand, resolve_launch};

    fn settings(shell: &str, initial_command: &str) -> TerminalSettings {
        TerminalSettings {
            shell: shell.to_owned(),
            initial_command: initial_command.to_owned(),
            ..TerminalSettings::default()
        }
    }

    #[test]
    fn saved_shell_wins_over_environment() {
        assert_eq!(
            resolve_launch(&settings(" fish ", ""), HostOs::Unix, Some("/bin/zsh")),
            LaunchCommand {
                program: "fish".to_owned(),
                args: Vec::new()
            }
        );
    }

    #[test]
    fn unix_uses_environment_shell_when_unconfigured() {
        assert_eq!(
            resolve_launch(&settings("", ""), HostOs::Unix, Some(" /bin/zsh ")),
            LaunchCommand {
                program: "/bin/zsh".to_owned(),
                args: Vec::new()
            }
        );
    }

    #[test]
    fn unix_falls_back_to_sh_for_missing_or_empty_environment() {
        for environment in [None, Some("")] {
            assert_eq!(
                resolve_launch(&settings("", ""), HostOs::Unix, environment),
                LaunchCommand {
                    program: "/bin/sh".to_owned(),
                    args: Vec::new()
                }
            );
        }
    }

    #[test]
    fn windows_default_shell_has_no_arguments() {
        assert_eq!(
            resolve_launch(&settings("", ""), HostOs::Windows, Some("ignored")),
            LaunchCommand {
                program: "powershell.exe".to_owned(),
                args: Vec::new()
            }
        );
    }

    #[test]
    fn unix_command_runs_in_shell_then_returns_to_prompt() {
        assert_eq!(
            resolve_launch(&settings("/usr/bin/fish", "  echo \"two words\"  "), HostOs::Unix, None),
            LaunchCommand {
                program: "/bin/sh".to_owned(),
                args: vec![
                    "-c".to_owned(),
                    "\"$0\" -i -c \"$1\"; exec \"$0\"".to_owned(),
                    "/usr/bin/fish".to_owned(),
                    "echo \"two words\"".to_owned(),
                ],
            }
        );
    }

    #[test]
    fn windows_powershell_uses_no_exit_command_arguments() {
        assert_eq!(
            resolve_launch(&settings("powershell", "Get-Process"), HostOs::Windows, None),
            LaunchCommand {
                program: "powershell".to_owned(),
                args: vec!["-NoExit".to_owned(), "-Command".to_owned(), "Get-Process".to_owned()],
            }
        );
    }

    #[test]
    fn windows_pwsh_path_stem_is_case_insensitive() {
        assert_eq!(
            resolve_launch(
                &settings("C:\\Program Files\\PowerShell\\7\\PWSH.EXE", "Get-ChildItem"),
                HostOs::Windows,
                None,
            ),
            LaunchCommand {
                program: "\"C:\\Program Files\\PowerShell\\7\\PWSH.EXE\"".to_owned(),
                args: vec!["-NoExit".to_owned(), "-Command".to_owned(), "Get-ChildItem".to_owned()],
            }
        );
    }

    #[test]
    fn windows_cmd_uses_k_argument() {
        assert_eq!(
            resolve_launch(&settings("cmd.exe", "dir"), HostOs::Windows, None),
            LaunchCommand {
                program: "cmd.exe".to_owned(),
                args: vec!["/K".to_owned(), "dir".to_owned()]
            }
        );
    }

    #[test]
    fn unknown_windows_shell_quotes_and_escapes_command() {
        assert_eq!(
            resolve_launch(&settings("nu", "echo \"hello\""), HostOs::Windows, None),
            LaunchCommand {
                program: "nu".to_owned(),
                args: vec!["-c".to_owned(), "\"echo \\\"hello\\\"\"".to_owned()],
            }
        );
    }

    #[test]
    fn windows_whitespace_program_is_quoted_without_or_with_command() {
        assert_eq!(
            resolve_launch(&settings("C:\\Tools\\my shell.exe", ""), HostOs::Windows, None),
            LaunchCommand {
                program: "\"C:\\Tools\\my shell.exe\"".to_owned(),
                args: Vec::new()
            }
        );
        assert_eq!(
            resolve_launch(&settings("C:\\Tools\\my shell.exe", "run"), HostOs::Windows, None),
            LaunchCommand {
                program: "\"C:\\Tools\\my shell.exe\"".to_owned(),
                args: vec!["-c".to_owned(), "\"run\"".to_owned()],
            }
        );
    }

    #[test]
    fn whitespace_only_settings_use_defaults_and_no_command() {
        assert_eq!(
            resolve_launch(&settings(" \t ", " \n "), HostOs::Windows, None),
            LaunchCommand {
                program: "powershell.exe".to_owned(),
                args: Vec::new()
            }
        );
    }
}
