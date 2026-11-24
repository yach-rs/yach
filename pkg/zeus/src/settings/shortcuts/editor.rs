use gpui::{
    Anchor, AnyElement, App, Context, Keystroke, KeystrokeEvent, Role, WeakEntity, Window, div, prelude::*, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    popover::{Popover, PopoverState},
};
use tokio::sync::oneshot;

use crate::utils::host_os::host_os;
use hades::utils::error::YachError;
use {
    crate::application::theme::mono_text, crate::application::theme::ticket_heading,
    crate::commands::keyboard::EffectiveBinding, crate::commands::keyboard::EffectiveBindingProvider,
    crate::commands::keyboard::intercept_recording, crate::components::Button, crate::labels::shortcuts,
};
use {
    crate::settings::store::BindingOverride, crate::settings::store::KeybindingOverridesSettings,
    crate::settings::store::Workspace, crate::settings::store::save_keybinding_changes,
};

use super::super::edit::read_section;

use super::overlay::KeyboardShortcuts;
use super::table;
use super::types::{BindingDraft, BindingKey, EditorMode, LoadState};

const KEYBINDING_OVERRIDES_SECTION: &str = "keybinding_overrides";

impl KeyboardShortcuts {
    pub(super) fn open_create(&mut self, cx: &mut Context<Self>) {
        let Some(binding) = self.selected_binding(EffectiveBindingProvider::global(cx).bindings()) else {
            return;
        };
        self.stop_recording();
        self.save_failure = None;
        self.save_response_unavailable = false;
        self.draft = Some(BindingDraft {
            mode: EditorMode::Create,
            command_id: binding.command_id,
            action_label: binding.label,
            workspaces: EffectiveBindingProvider::global(cx)
                .bindings()
                .iter()
                .filter(|row| row.command_id == binding.command_id)
                .map(|row| row.workspace)
                .collect(),
            keystrokes: String::new(),
            recorded: false,
            invalid: false,
            show_matches: false,
            replace_conflicts: false,
        });
        cx.notify();
    }

    pub(super) fn open_edit(&mut self, key: BindingKey, cx: &mut Context<Self>) {
        let Some(binding) = EffectiveBindingProvider::global(cx)
            .bindings()
            .iter()
            .find(|binding| binding.command_id == key.command_id && binding.workspace == key.workspace)
        else {
            return;
        };
        self.stop_recording();
        self.save_failure = None;
        self.save_response_unavailable = false;
        self.draft = Some(BindingDraft {
            mode: EditorMode::Edit,
            command_id: binding.command_id,
            action_label: binding.label,
            workspaces: EffectiveBindingProvider::global(cx)
                .bindings()
                .iter()
                .filter(|row| row.command_id == binding.command_id)
                .map(|row| row.workspace)
                .collect(),
            keystrokes: binding.keystrokes.clone().unwrap_or_default(),
            recorded: false,
            invalid: false,
            show_matches: false,
            replace_conflicts: false,
        });
        cx.notify();
    }

    fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_pending || self.draft.is_none() || self.recording {
            return;
        }
        if let Some(draft) = self.draft.as_mut() {
            draft.keystrokes.clear();
            draft.recorded = false;
            draft.invalid = false;
            draft.show_matches = false;
        }
        self.save_failure = None;
        self.save_response_unavailable = false;
        self.recording = true;
        let weak = cx.weak_entity();
        self.recording_subscription = Some(intercept_recording(
            cx,
            window.window_handle(),
            move |event: &KeystrokeEvent, _, cx| {
                let escape = event.keystroke.key == "escape";
                let stroke = event.keystroke.unparse(cx.platform_info().os);
                let _ = weak.update(cx, |this, cx| this.record_input(stroke, escape, cx));
            },
        ));
        cx.notify();
    }

    fn record_input(&mut self, stroke: String, escape: bool, cx: &mut Context<Self>) {
        if !self.recording {
            return;
        }
        if escape {
            self.finish_recording(cx);
            return;
        }
        if let Some(draft) = self.draft.as_mut() {
            if stroke.trim().is_empty() || Keystroke::parse_with_os(&stroke, host_os()).is_err() {
                draft.invalid = true;
            } else {
                if !draft.keystrokes.is_empty() {
                    draft.keystrokes.push(' ');
                }
                draft.keystrokes.push_str(&stroke);
                draft.recorded = true;
                draft.invalid = !valid_sequence(&draft.keystrokes);
                draft.show_matches = false;
            }
        }
        self.save_failure = None;
        self.save_response_unavailable = false;
        cx.notify();
    }

    fn finish_recording(&mut self, cx: &mut Context<Self>) {
        self.stop_recording();
        if let Some(draft) = self.draft.as_mut() {
            draft.invalid = !valid_sequence(&draft.keystrokes);
        }
        cx.notify();
    }

    pub(super) fn stop_recording(&mut self) {
        self.recording = false;
        self.recording_subscription = None;
    }

    pub(super) fn cancel_editor(&mut self, cx: &mut Context<Self>) {
        if self.save_pending {
            return;
        }
        self.stop_recording();
        self.draft = None;
        self.save_failure = None;
        self.save_response_unavailable = false;
        cx.notify();
    }

    pub(super) fn save_binding(&mut self, cx: &mut Context<Self>) {
        if self.save_pending || self.recording {
            return;
        }
        let Some(changes) = self.prepare_save(cx) else {
            return;
        };
        self.save_pending = true;
        self.save_failure = None;
        self.save_response_unavailable = false;
        let runtime = self.runtime.clone();
        let bus = self.bus.clone();
        let (sender, result) = oneshot::channel();
        runtime.spawn(async move {
            let _ = sender.send(
                save_keybinding_changes(&bus, changes)
                    .await
                    .map_err(YachError::from),
            );
        });
        cx.spawn(async move |weak, cx| {
            let outcome = result.await;
            let _ = weak.update(cx, |this, cx| this.finish_save(outcome, cx));
        })
        .detach();
        cx.notify();
    }

    fn prepare_save(&mut self, cx: &mut Context<Self>) -> Option<Vec<BindingOverride>> {
        let (command_id, workspaces, keystrokes, eligible, invalid) = {
            let draft = self.draft.as_ref()?;
            if draft.workspaces.is_empty() {
                return None;
            }
            let valid = draft.keystrokes.is_empty() || valid_sequence(&draft.keystrokes);
            (
                draft.command_id.to_owned(),
                draft.workspaces.clone(),
                draft.keystrokes.clone(),
                !draft.invalid && draft.recorded && valid,
                draft.invalid || (draft.recorded && !valid),
            )
        };
        if invalid {
            if let Some(draft) = self.draft.as_mut() {
                draft.invalid = true;
            }
            cx.notify();
        }
        if !eligible {
            return None;
        }
        let provider = EffectiveBindingProvider::global(cx);
        let conflicts = workspaces
            .iter()
            .flat_map(|workspace| provider.overlapping(&command_id, *workspace, &keystrokes))
            .fold(Vec::new(), |mut conflicts, binding| {
                if !conflicts.iter().any(|prior: &EffectiveBinding| {
                    prior.command_id == binding.command_id && prior.workspace == binding.workspace
                }) {
                    conflicts.push(binding.clone());
                }
                conflicts
            });
        plan_binding_changes(
            &command_id,
            &workspaces,
            keystrokes,
            &conflicts,
            self.draft
                .as_ref()
                .is_some_and(|draft| draft.replace_conflicts),
        )
    }

    fn finish_save(
        &mut self,
        outcome: Result<Result<(), YachError>, oneshot::error::RecvError>,
        cx: &mut Context<Self>,
    ) {
        self.save_pending = false;
        match outcome {
            Ok(Ok(())) => {
                self.load_state = LoadState::Loaded;
                self.draft = None;
                self.save_failure = None;
            }
            Ok(Err(error)) => self.save_failure = Some(error),
            Err(_) => self.save_response_unavailable = true,
        }
        cx.notify();
    }

    fn selected_binding<'a>(&self, bindings: &'a [EffectiveBinding]) -> Option<&'a EffectiveBinding> {
        let selected = self.selected?;
        bindings
            .iter()
            .find(|binding| binding.command_id == selected.command_id && binding.workspace == selected.workspace)
    }
}

pub(super) fn load_overrides(view: &mut KeyboardShortcuts, cx: &mut Context<KeyboardShortcuts>) {
    view.load_state = LoadState::Loading;
    view.save_failure = None;
    view.save_response_unavailable = false;
    cx.notify();
    let runtime = view.runtime.clone();
    let bus = view.bus.clone();
    let (sender, result) = oneshot::channel();
    runtime.spawn(async move {
        let _ = sender.send(read_section::<KeybindingOverridesSettings>(&bus, KEYBINDING_OVERRIDES_SECTION).await);
    });
    cx.spawn(async move |weak, cx| match result.await {
        Ok(Ok(_settings)) => {
            let _ = weak.update(cx, |this, cx| {
                this.load_state = LoadState::Loaded;
                cx.notify();
            });
        }
        Ok(Err(error)) => {
            let _ = weak.update(cx, |this, cx| {
                this.load_state = LoadState::Failed(error);
                cx.notify();
            });
        }
        Err(_) => {
            let _ = weak.update(cx, |this, cx| {
                this.load_state = LoadState::Unavailable;
                cx.notify();
            });
        }
    })
    .detach();
}

fn plan_binding_changes(
    command_id: &str,
    workspaces: &[Workspace],
    keystrokes: String,
    conflicts: &[EffectiveBinding],
    replace_conflicts: bool,
) -> Option<Vec<BindingOverride>> {
    let mut unique_conflicts = Vec::new();
    for conflict in conflicts {
        if !unique_conflicts.iter().any(|prior: &&EffectiveBinding| {
            prior.command_id == conflict.command_id && prior.workspace == conflict.workspace
        }) {
            unique_conflicts.push(conflict);
        }
    }
    if !unique_conflicts.is_empty() && !replace_conflicts {
        return None;
    }
    let binding = (!keystrokes.is_empty()).then_some(keystrokes);
    let mut changes = workspaces
        .iter()
        .map(|workspace| BindingOverride {
            command_id: command_id.to_owned(),
            workspace: *workspace,
            binding: binding.clone(),
        })
        .collect::<Vec<_>>();
    changes.extend(
        unique_conflicts
            .into_iter()
            .map(|conflict| BindingOverride {
                command_id: conflict.command_id.to_owned(),
                workspace: conflict.workspace,
                binding: None,
            }),
    );
    Some(changes)
}

pub(super) fn toolbar(
    view: &KeyboardShortcuts,
    _window: &mut Window,
    cx: &mut Context<KeyboardShortcuts>,
) -> impl IntoElement {
    let enabled = matches!(view.load_state, LoadState::Loaded)
        && view.selected.is_some()
        && !view.save_pending
        && view.draft.is_none();
    let weak = cx.weak_entity();
    let edit = Button::new("binding-edit")
        .text()
        .label(shortcuts::EDIT_BINDING)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .disabled(!enabled)
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(key) = this.selected {
                this.open_edit(key, cx);
            }
        }));
    let create_trigger = Button::new("binding-create-trigger")
        .label(shortcuts::CREATE_BINDING)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .disabled(!enabled);
    let popover = Popover::new("binding-editor-popover")
        .trigger(create_trigger)
        .open(view.draft.is_some())
        .track_focus(&view.editor_focus)
        .anchor(Anchor::TopLeft)
        .offset(px(8.0))
        .overlay_closable(false)
        .appearance(false)
        .bg(cx.theme().popover)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(4.0))
        .w(px(440.0))
        .max_h(rems(32.0))
        .p(px(20.0))
        .on_open_change({
            let weak = weak.clone();
            move |opened, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if *opened {
                        if this.draft.is_none() {
                            this.open_create(cx);
                        }
                    } else {
                        this.cancel_editor(cx);
                    }
                });
            }
        })
        .content({
            let weak = weak.clone();
            move |_, window, cx| render_content(weak.clone(), window, cx)
        });

    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(edit)
        .child(popover)
}

fn render_content(
    weak: WeakEntity<KeyboardShortcuts>,
    _window: &mut Window,
    cx: &mut Context<PopoverState>,
) -> AnyElement {
    let Ok((draft, recording, saving, failed, unavailable, matches, conflicts, editor_focus)) =
        weak.read_with(cx, |view, cx| {
            let draft = view.draft.clone();
            let matches = draft
                .as_ref()
                .map_or_else(Vec::new, |draft| matching_bindings(draft, cx));
            let conflicts = draft.as_ref().map_or_else(Vec::new, |draft| {
                draft
                    .workspaces
                    .iter()
                    .flat_map(|workspace| {
                        EffectiveBindingProvider::global(cx)
                            .overlapping(draft.command_id, *workspace, &draft.keystrokes)
                            .into_iter()
                            .cloned()
                    })
                    .fold(Vec::new(), |mut all, item| {
                        if !all.iter().any(|prior: &EffectiveBinding| {
                            prior.command_id == item.command_id && prior.workspace == item.workspace
                        }) {
                            all.push(item);
                        }
                        all
                    })
            });
            (
                draft,
                view.recording,
                view.save_pending,
                view.save_failure.is_some(),
                view.save_response_unavailable,
                matches,
                conflicts,
                view.editor_focus.clone(),
            )
        })
    else {
        return div().into_any_element();
    };
    let Some(draft) = draft else {
        return div().into_any_element();
    };
    let heading = match draft.mode {
        EditorMode::Create => shortcuts::CREATE_BINDING,
        EditorMode::Edit => shortcuts::EDIT_BINDING,
    };
    let show_matches = draft.recorded && !draft.invalid && valid_sequence(&draft.keystrokes);
    let recording_controls = render_recording_controls(&draft, recording, weak.clone(), cx);
    div()
        .id("binding-editor-content")
        .flex()
        .flex_col()
        .gap(px(16.0))
        .track_focus(&editor_focus)
        .when(saving, |this| {
            this.capture_key_down(|event, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
            })
        })
        .role(Role::Dialog)
        .aria_label(heading)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(ticket_heading(heading))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(draft.action_label),
                ),
        )
        .child(recording_controls)
        .child(render_conflicts(&conflicts, cx))
        .when(draft.invalid, |this| {
            this.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(shortcuts::INVALID_RECORDING),
            )
        })
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(shortcuts::WORKSPACE),
                )
                .child(div().child(table::workspace_scope(&draft.workspaces))),
        )
        .child(render_match_section(
            &draft,
            &matches,
            show_matches && !recording,
            weak.clone(),
            cx,
        ))
        .child(render_save_controls(
            &draft,
            recording,
            saving,
            failed || unavailable,
            &conflicts,
            weak,
            cx,
        ))
        .into_any_element()
}

fn render_recording_controls(
    draft: &BindingDraft,
    recording: bool,
    weak: WeakEntity<KeyboardShortcuts>,
    cx: &Context<PopoverState>,
) -> impl IntoElement {
    let field_label = if recording {
        shortcuts::RECORDING
    } else {
        shortcuts::RECORD_KEYSTROKE
    };
    let recorded = (!recording && !draft.keystrokes.is_empty()).then(|| table::display_sequence(&draft.keystrokes));
    let field = Button::new("binding-recording-field").ghost();
    let field = match recorded {
        Some(sequence) => field.child(mono_text(sequence)),
        None => field.label(field_label),
    };
    let field = field
        .accessibility_label(shortcuts::RECORDING_INSTRUCTIONS)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .w_full()
        .border_1()
        .border_color(if recording { cx.theme().ring } else { cx.theme().border })
        .on_click({
            let weak = weak.clone();
            move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.recording {
                        this.finish_recording(cx);
                    } else {
                        this.start_recording(window, cx);
                    }
                });
            }
        });
    let clear = Button::new("binding-clear")
        .text()
        .label(shortcuts::REMOVE_BINDING)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .on_click({
            let weak = weak.clone();
            move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.clear_binding(cx));
            }
        });
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(shortcuts::KEYSTROKE),
                )
                .child(clear),
        )
        .child(field)
        .child(
            div()
                .mt(px(4.0))
                .text_size(rems(0.75))
                .text_color(cx.theme().muted_foreground)
                .child(shortcuts::RECORDING_INSTRUCTIONS),
        )
}

fn render_match_section(
    draft: &BindingDraft,
    matches: &[EffectiveBinding],
    can_view: bool,
    weak: WeakEntity<KeyboardShortcuts>,
    cx: &Context<PopoverState>,
) -> impl IntoElement {
    let button = Button::new("binding-view-matches")
        .text()
        .label(shortcuts::VIEW_MATCHES)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .disabled(!can_view)
        .on_click({
            let weak = weak.clone();
            move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(draft) = this.draft.as_mut() {
                        draft.show_matches = !draft.show_matches;
                    }
                    cx.notify();
                });
            }
        });
    let matches_view = if draft.show_matches && can_view {
        render_matches(matches, cx)
    } else {
        div().into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(shortcuts::MATCHING_BINDINGS),
                )
                .child(button),
        )
        .child(matches_view)
}

fn render_save_controls(
    draft: &BindingDraft,
    recording: bool,
    saving: bool,
    failed: bool,
    conflicts: &[EffectiveBinding],
    weak: WeakEntity<KeyboardShortcuts>,
    cx: &Context<PopoverState>,
) -> impl IntoElement {
    let save_label = if saving {
        shortcuts::SAVING_BINDING
    } else if failed {
        shortcuts::RETRY
    } else {
        shortcuts::SAVE
    };
    let replace = Button::new("binding-replace-conflicts")
        .text()
        .label(shortcuts::REPLACE_CONFLICTS)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .disabled(saving || conflicts.is_empty())
        .on_click({
            let weak = weak.clone();
            move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.replace_conflicts(cx));
            }
        });
    let save = Button::new("binding-save")
        .primary()
        .label(save_label)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .disabled(
            saving
                || recording
                || draft.invalid
                || (!draft.keystrokes.is_empty() && !valid_sequence(&draft.keystrokes))
                || !draft.recorded
                || !conflicts.is_empty(),
        )
        .on_click({
            let weak = weak.clone();
            move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.save_binding(cx));
            }
        });
    let cancel = Button::new("binding-cancel")
        .secondary()
        .label(shortcuts::CANCEL)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .disabled(saving)
        .on_click(move |_, _, cx| {
            let _ = weak.update(cx, |this, cx| this.cancel_editor(cx));
        });
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .pt(px(4.0))
        .when(failed, |this| {
            this.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(shortcuts::SAVE_FAILED),
            )
        })
        .when(saving, |this| this.child(div().child(shortcuts::SAVING_BINDING)))
        .child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .child(cancel)
                .when(!conflicts.is_empty(), |this| this.child(replace))
                .child(save),
        )
}

fn render_matches(bindings: &[EffectiveBinding], cx: &Context<PopoverState>) -> AnyElement {
    if bindings.is_empty() {
        return div()
            .child(shortcuts::NO_MATCHING_KEYSTROKES)
            .into_any_element();
    }
    let rows = bindings
        .iter()
        .map(|binding| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().child(binding.label))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(table::workspace_label(binding.workspace)),
                )
                .child(mono_text(
                    binding
                        .keystrokes
                        .as_deref()
                        .map(table::display_sequence)
                        .unwrap_or_else(|| shortcuts::UNBOUND.to_owned()),
                ))
        })
        .collect::<Vec<_>>();
    div()
        .flex()
        .flex_col()
        .w_full()
        .children(rows)
        .into_any_element()
}

fn render_conflicts(bindings: &[EffectiveBinding], cx: &Context<PopoverState>) -> AnyElement {
    if bindings.is_empty() {
        return div().into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_color(cx.theme().danger)
        .child(shortcuts::CONFLICT_WARNING)
        .children(bindings.iter().map(|binding| {
            div().child(shortcuts::conflict_row(
                binding.label,
                table::workspace_label(binding.workspace),
            ))
        }))
        .into_any_element()
}

fn matching_bindings(draft: &BindingDraft, cx: &App) -> Vec<EffectiveBinding> {
    let Some(recorded) = parse_sequence(&draft.keystrokes) else {
        return Vec::new();
    };
    EffectiveBindingProvider::global(cx)
        .bindings()
        .iter()
        .filter(|binding| {
            binding.command_id != draft.command_id
                && binding
                    .keystrokes
                    .as_deref()
                    .and_then(parse_sequence)
                    .as_ref()
                    == Some(&recorded)
        })
        .cloned()
        .collect()
}

pub(super) fn valid_sequence(sequence: &str) -> bool {
    parse_sequence(sequence).is_some()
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

#[cfg(test)]
mod test {
    use {
        crate::commands::keyboard::BindingSource, crate::commands::keyboard::EffectiveBinding,
        crate::settings::store::Workspace,
    };

    use super::*;

    fn effective(command_id: &'static str, workspace: Workspace, keystrokes: Option<&str>) -> EffectiveBinding {
        EffectiveBinding {
            command_id,
            label: command_id,
            keystrokes: keystrokes.map(str::to_owned),
            workspace,
            source: BindingSource::Default,
        }
    }

    #[test]
    fn ordinary_save_refuses_conflicts() {
        let conflict = effective("yach.conflict", Workspace::Dashboard, Some("secondary-r"));
        assert!(
            plan_binding_changes(
                "yach.target",
                &[Workspace::Dashboard],
                "secondary-r".into(),
                &[conflict],
                false
            )
            .is_none()
        );
    }

    #[test]
    fn replacement_unbinds_all_unique_supplied_conflicts() {
        let global = effective("yach.global-conflict", Workspace::Global, Some("secondary-r"));
        let read = effective("yach.read-conflict", Workspace::Dashboard, Some("secondary-r"));
        let changes = plan_binding_changes(
            "yach.target",
            &[Workspace::Dashboard, Workspace::Chat],
            "secondary-r".into(),
            &[global.clone(), read.clone()],
            true,
        )
        .unwrap();
        assert_eq!(changes.len(), 4);
        assert_eq!(
            changes
                .iter()
                .filter(|row| row.command_id == "yach.target")
                .count(),
            2
        );
        assert!(changes.iter().any(|row| row.command_id == "yach.target"
            && row.workspace == Workspace::Dashboard
            && row.binding.as_deref() == Some("secondary-r")));
        assert!(changes.iter().any(|row| row.command_id == "yach.target"
            && row.workspace == Workspace::Chat
            && row.binding.as_deref() == Some("secondary-r")));
        for conflict in [&global, &read] {
            assert_eq!(
                changes
                    .iter()
                    .filter(|row| row.command_id == conflict.command_id
                        && row.workspace == conflict.workspace
                        && row.binding.is_none())
                    .count(),
                1
            );
        }
    }

    #[test]
    fn global_conflict_seen_from_multiple_workspaces_is_unbound_once() {
        let conflict = effective("yach.global-conflict", Workspace::Global, Some("secondary-r"));
        let changes = plan_binding_changes(
            "yach.target",
            &[Workspace::Dashboard, Workspace::Chat],
            "secondary-r".into(),
            &[conflict.clone(), conflict],
            true,
        )
        .unwrap();
        assert_eq!(
            changes
                .iter()
                .filter(|row| row.command_id == "yach.global-conflict" && row.binding.is_none())
                .count(),
            1
        );
    }

    #[test]
    fn clearing_target_binding_is_an_explicit_unbind() {
        let changes = plan_binding_changes("yach.target", &[Workspace::Dashboard], String::new(), &[], false).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].command_id, "yach.target");
        assert_eq!(changes[0].workspace, Workspace::Dashboard);
        assert!(changes[0].binding.is_none());
    }

    #[test]
    fn target_gets_one_binding_row_for_each_declared_scope() {
        let changes = plan_binding_changes(
            "yach.target",
            &[Workspace::Dashboard, Workspace::Chat],
            "secondary-r".into(),
            &[],
            false,
        )
        .unwrap();
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .all(|row| row.command_id == "yach.target" && row.binding.as_deref() == Some("secondary-r"))
        );
        assert_eq!(
            changes.iter().map(|row| row.workspace).collect::<Vec<_>>(),
            [Workspace::Dashboard, Workspace::Chat]
        );
    }
}
