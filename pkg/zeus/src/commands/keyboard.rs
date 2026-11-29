//! Effective keyboard bindings derived solely from compiled command registrations.

use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, KeystrokeEvent, Subscription,
    Unbind, Window,
};
use tokio::sync::watch;

use crate::commands::{self, Command, CommandScope};
use crate::utils::host_os::host_os;
use {crate::settings::store::KeybindingOverridesSettings, crate::settings::store::Workspace};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BindingSource {
    Default,
    SavedOverride,
}

/// One command's effective binding in a concrete workspace, including its default fallback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EffectiveBinding {
    pub(crate) command_id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) keystrokes: Option<String>,
    pub(crate) workspace: Workspace,
    pub(crate) source: BindingSource,
}

/// Shared projection used by the keymap and command/shortcut surfaces.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct EffectiveBindingProvider {
    bindings: Vec<EffectiveBinding>,
}

impl Global for EffectiveBindingProvider {}

impl EffectiveBindingProvider {
    fn from_settings(settings: &KeybindingOverridesSettings) -> Self {
        let mut bindings = Vec::new();
        for command in commands::COMMANDS {
            let workspaces = match command.scope() {
                CommandScope::Global => &[Workspace::Global][..],
                CommandScope::Workspaces(workspaces) => workspaces,
                CommandScope::Project => &[Workspace::Project, Workspace::Ticket],
                CommandScope::Ticket => &[Workspace::Ticket],
            };
            for &workspace in workspaces {
                let override_row = settings
                    .bindings
                    .iter()
                    .rev()
                    .find(|row| row.command_id == command.id() && row.workspace == workspace);
                let (keystrokes, source) = match override_row {
                    Some(row) => (row.binding.clone(), BindingSource::SavedOverride),
                    None => (command.default_shortcut().map(str::to_owned), BindingSource::Default),
                };
                bindings.push(EffectiveBinding {
                    command_id: command.id(),
                    label: command.label(),
                    keystrokes,
                    workspace,
                    source,
                });
            }
        }
        Self { bindings }
    }

    pub(crate) fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Returns all registered command rows, including commands without a shortcut.
    pub(crate) fn bindings(&self) -> &[EffectiveBinding] {
        &self.bindings
    }

    /// Resolves the explicit workspace row first, then its Global row.
    pub(crate) fn for_command(&self, command_id: &str, workspace: Workspace) -> Option<&EffectiveBinding> {
        self.bindings
            .iter()
            .find(|row| row.command_id == command_id && row.workspace == workspace)
            .or_else(|| {
                self.bindings
                    .iter()
                    .find(|row| row.command_id == command_id && row.workspace == Workspace::Global)
            })
    }

    /// Finds other command bindings whose keystrokes can overlap in the target scope.
    pub(crate) fn overlapping(
        &self,
        command_id: &str,
        workspace: Workspace,
        keystrokes: &str,
    ) -> Vec<&EffectiveBinding> {
        let Some(target) = parse_sequence(keystrokes) else {
            return Vec::new();
        };
        self.bindings
            .iter()
            .filter(|row| {
                row.command_id != command_id
                    && row.keystrokes.as_deref().is_some_and(|seq| {
                        parse_sequence(seq)
                            .as_ref()
                            .is_some_and(|other| sequences_overlap(&target, other))
                    })
            })
            .filter(|row| scopes_overlap(workspace, row.workspace))
            .collect()
    }
}

/// Installs command actions and refreshes bindings when typed Config changes.
pub(crate) fn init(cx: &mut App, mut updates: watch::Receiver<KeybindingOverridesSettings>) {
    crate::dashboard::Dashboard::bind_report_menu_keys(cx);
    let mut current = EffectiveBindingProvider::from_settings(&updates.borrow_and_update());
    install_bindings(cx, &current);
    cx.set_global(current.clone());
    cx.spawn(async move |cx| {
        while updates.changed().await.is_ok() {
            let next = EffectiveBindingProvider::from_settings(&updates.borrow_and_update());
            if next == current {
                continue;
            }
            cx.update(|cx| {
                install_bindings(cx, &next);
                cx.set_global(next.clone());
                cx.refresh_windows();
            });
            current = next;
        }
    })
    .detach();
}

pub(crate) fn workspace_key_context(workspace: Workspace) -> &'static str {
    match workspace {
        Workspace::Global => "YachWorkspaceGlobal",
        Workspace::Dashboard => "YachWorkspaceDashboard",
        Workspace::Chat => "YachWorkspaceChat",
        Workspace::Project => "YachWorkspaceProject",
        Workspace::Ticket => "YachWorkspaceTicket",
        Workspace::Workshop => "YachWorkspaceWorkshop",
    }
}

pub(crate) fn intercept_recording(
    cx: &mut App,
    editor_window: AnyWindowHandle,
    mut record: impl FnMut(&KeystrokeEvent, &mut Window, &mut App) + 'static,
) -> Subscription {
    cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle() == editor_window {
            cx.stop_propagation();
            record(event, window, cx);
        }
    })
}

fn install_bindings(cx: &mut App, provider: &EffectiveBindingProvider) {
    let preserved: Vec<KeyBinding> = {
        let keymap = cx.key_bindings();
        keymap
            .borrow()
            .bindings()
            .filter(|binding| !is_command_binding(binding))
            .cloned()
            .collect()
    };
    cx.clear_key_bindings();
    cx.bind_keys(preserved);
    let runtime_bindings = runtime_bindings(provider, cx);
    cx.bind_keys(runtime_bindings);
}

fn is_command_binding(binding: &KeyBinding) -> bool {
    commands::COMMANDS
        .iter()
        .any(|command| binding.action().name() == command.action().name())
        || binding
            .action()
            .as_any()
            .downcast_ref::<Unbind>()
            .is_some_and(|unbind| {
                commands::COMMANDS
                    .iter()
                    .any(|command| unbind.0.as_ref() == command.action().name())
            })
}

fn runtime_bindings(provider: &EffectiveBindingProvider, cx: &App) -> Vec<KeyBinding> {
    let mut result = Vec::new();
    for command in commands::COMMANDS {
        for row in provider
            .bindings()
            .iter()
            .filter(|row| row.command_id == command.id())
        {
            let binding = row
                .keystrokes
                .as_deref()
                .filter(|sequence| valid_keystrokes(sequence));
            if row.source == BindingSource::SavedOverride
                && let Some(default) = command
                    .default_shortcut()
                    .filter(|default| Some(*default) != binding)
                && let Some(unbind) = unbind_binding(*command, default, row.workspace, cx)
            {
                result.push(unbind);
            }
            if let Some(binding) = binding
                && let Some(key_binding) = key_binding(*command, binding, row.workspace, cx)
            {
                result.push(key_binding);
            }
            if row.source == BindingSource::Default
                && let Some(alternate) = command
                    .alternate_shortcut()
                    .filter(|sequence| valid_keystrokes(sequence))
                && let Some(key_binding) = key_binding(*command, alternate, row.workspace, cx)
            {
                result.push(key_binding);
            }
        }
    }
    result
}

/// The binding context for a sequence: keys typed without Ctrl, Alt or the platform key never fire while
/// a text input has focus, so `j` or Enter keep typing there.
fn binding_context(sequence: &str, workspace: Workspace) -> Option<Rc<KeyBindingContextPredicate>> {
    let plain = parse_sequence(sequence)?.iter().all(|stroke| {
        let modifiers = stroke.modifiers;
        !(modifiers.control || modifiers.alt || modifiers.platform || modifiers.function)
    });
    let context = workspace_key_context(workspace);
    let predicate = if plain {
        KeyBindingContextPredicate::parse(&[context, " && !Input"].concat())
    } else {
        KeyBindingContextPredicate::parse(context)
    };
    predicate.ok().map(Rc::new)
}

fn key_binding(command: &'static dyn Command, sequence: &str, workspace: Workspace, cx: &App) -> Option<KeyBinding> {
    let context = binding_context(sequence, workspace)?;
    KeyBinding::load(sequence, command.action(), Some(context), false, None, cx).ok()
}

fn unbind_binding(command: &'static dyn Command, sequence: &str, workspace: Workspace, cx: &App) -> Option<KeyBinding> {
    let context = binding_context(sequence, workspace)?;
    KeyBinding::load(
        sequence,
        Box::new(Unbind(command.action().name().into())),
        Some(context),
        false,
        None,
        cx,
    )
    .ok()
}

fn valid_keystrokes(sequence: &str) -> bool {
    let mut strokes = sequence.split_whitespace();
    strokes
        .next()
        .is_some_and(|stroke| Keystroke::parse_with_os(stroke, host_os()).is_ok())
        && strokes.all(|stroke| Keystroke::parse_with_os(stroke, host_os()).is_ok())
}

fn parse_sequence(sequence: &str) -> Option<Vec<Keystroke>> {
    let mut strokes = sequence.split_whitespace();
    let first = Keystroke::parse_with_os(strokes.next()?, host_os()).ok()?;
    let mut parsed = vec![first];
    for stroke in strokes {
        parsed.push(Keystroke::parse_with_os(stroke, host_os()).ok()?);
    }
    Some(parsed)
}

fn sequences_overlap(left: &[Keystroke], right: &[Keystroke]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn scopes_overlap(left: Workspace, right: Workspace) -> bool {
    left == Workspace::Global || right == Workspace::Global || left == right
}

#[cfg(test)]
mod tests {
    use super::{BindingSource, EffectiveBinding, EffectiveBindingProvider};
    use {
        crate::settings::store::BindingOverride, crate::settings::store::KeybindingOverridesSettings,
        crate::settings::store::Workspace,
    };

    fn settings(bindings: Vec<BindingOverride>) -> KeybindingOverridesSettings {
        KeybindingOverridesSettings { version: 1, bindings }
    }

    #[test]
    fn registered_stable_ids_receive_compiled_default_bindings() {
        let provider = EffectiveBindingProvider::from_settings(&settings(Vec::new()));
        assert!(provider.bindings().iter().any(|row| {
            row.command_id == "yach.open-settings" && row.keystrokes.is_some() && row.source == BindingSource::Default
        }));
    }

    #[test]
    fn explicit_unbind_is_an_override_without_default_fallback() {
        let provider = EffectiveBindingProvider::from_settings(&settings(vec![BindingOverride {
            command_id: "yach.open-settings".to_owned(),
            workspace: Workspace::Global,
            binding: None,
        }]));
        let row = provider
            .for_command("yach.open-settings", Workspace::Global)
            .unwrap();
        assert_eq!(row.keystrokes, None);
        assert_eq!(row.source, BindingSource::SavedOverride);
    }

    #[test]
    fn overlaps_account_for_workspace_scope_and_sequence_prefixes() {
        let mut provider = EffectiveBindingProvider::from_settings(&settings(vec![
            BindingOverride {
                command_id: "yach.open-settings".to_owned(),
                workspace: Workspace::Global,
                binding: Some("ctrl+k".to_owned()),
            },
            BindingOverride {
                command_id: "yach.open-command-palette".to_owned(),
                workspace: Workspace::Global,
                binding: Some("ctrl+k ctrl+w".to_owned()),
            },
        ]));
        let settings_binding = provider
            .for_command("yach.open-settings", Workspace::Global)
            .unwrap();
        assert_eq!(settings_binding.keystrokes.as_deref(), Some("ctrl+k"));
        assert_eq!(settings_binding.source, BindingSource::SavedOverride);
        let palette_binding = provider
            .for_command("yach.open-command-palette", Workspace::Global)
            .unwrap();
        assert_eq!(palette_binding.keystrokes.as_deref(), Some("ctrl+k ctrl+w"));
        assert_eq!(palette_binding.source, BindingSource::SavedOverride);

        provider.bindings.extend([
            EffectiveBinding {
                command_id: "yach.open-keyboard-shortcuts",
                label: "Keyboard shortcuts",
                keystrokes: Some("ctrl+k".to_owned()),
                workspace: Workspace::Chat,
                source: BindingSource::SavedOverride,
            },
            EffectiveBinding {
                command_id: "yach.open-command-palette",
                label: "Command palette",
                keystrokes: Some("ctrl+q".to_owned()),
                workspace: Workspace::Dashboard,
                source: BindingSource::SavedOverride,
            },
        ]);
        assert!(
            provider
                .bindings()
                .iter()
                .any(|row| { row.command_id == "yach.open-keyboard-shortcuts" && row.workspace == Workspace::Chat })
        );
        assert!(
            provider
                .bindings()
                .iter()
                .any(|row| { row.command_id == "yach.open-command-palette" && row.workspace == Workspace::Dashboard })
        );

        let overlaps = provider.overlapping("other", Workspace::Dashboard, "ctrl+k");
        assert!(
            overlaps
                .iter()
                .any(|row| row.command_id == "yach.open-settings")
        );
        assert!(
            overlaps
                .iter()
                .any(|row| row.command_id == "yach.open-command-palette")
        );
        assert!(!overlaps.iter().any(|row| {
            (row.command_id == "yach.open-command-palette" && row.workspace == Workspace::Dashboard)
                || (row.command_id == "yach.open-keyboard-shortcuts" && row.workspace == Workspace::Chat)
        }));
        assert!(super::scopes_overlap(Workspace::Global, Workspace::Chat));
        assert!(!super::scopes_overlap(Workspace::Dashboard, Workspace::Chat));
    }
}
