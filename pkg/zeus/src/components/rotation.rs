//! Shared per-mechanism secret entry and rotation-decision assembly.

use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, IntoElement, Render, Window, div, px};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};

use crate::labels::identity as labels;
use hades::enclave::{RootMechanism, RootMechanismKind, RotationAction, RotationDecision, SecretString};

struct RotationRow {
    mechanism: RootMechanism,
    input: Entity<InputState>,
    remove: bool,
}

/// Stateful wrapping decisions shared by root-rotation entry points.
pub(crate) struct RotationDecisions {
    rows: Vec<RotationRow>,
}

/// Signals that a mechanism's retained-or-removed choice changed.
pub(crate) struct RotationChanged;

impl EventEmitter<RotationChanged> for RotationDecisions {}

impl RotationDecisions {
    /// Creates masked secret fields for every existing root mechanism.
    pub(crate) fn new(mechanisms: Vec<RootMechanism>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rows = mechanisms
            .into_iter()
            .map(|mechanism| RotationRow {
                mechanism,
                input: cx.new(|cx| InputState::new(window, cx).masked(true)),
                remove: false,
            })
            .collect();
        Self { rows }
    }

    /// Whether every mechanism is marked for removal.
    pub(crate) fn has_zero_retained(&self) -> bool {
        self.rows.iter().all(|row| row.remove)
    }

    /// Clears and drops any entered secret without producing decisions.
    pub(crate) fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in &self.rows {
            drop(SecretString::new(take_text(&row.input, window, cx)));
        }
    }

    /// Collects the selected action for each mechanism, clearing field contents as they are taken.
    pub(crate) fn take_decisions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<RotationDecision> {
        self.rows
            .iter()
            .map(|row| {
                let value = take_text(&row.input, window, cx);
                let action = if row.remove {
                    drop(SecretString::new(value));
                    RotationAction::Remove
                } else {
                    match row.mechanism.kind {
                        RootMechanismKind::Password => RotationAction::UpdatePassword(SecretString::new(value)),
                        RootMechanismKind::Fido2 => RotationAction::UpdateFido {
                            pin: optional_secret(value),
                        },
                    }
                };
                RotationDecision {
                    mechanism_id: row.mechanism.id,
                    action,
                }
            })
            .collect()
    }
}

impl Render for RotationDecisions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap(px(12.0));
        for (index, row) in self.rows.iter().enumerate() {
            let mut item = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(row.mechanism.label.clone());
            if !row.remove {
                item = item
                    .child(match row.mechanism.kind {
                        RootMechanismKind::Password => labels::PASSPHRASE,
                        RootMechanismKind::Fido2 => labels::FIDO_PIN,
                    })
                    .child(Input::new(&row.input));
            }
            item = item.child(
                div().flex().flex_row().items_center().gap(px(8.0)).child(
                    Button::new(("rotation-choice", index))
                        .text()
                        .label(if row.remove {
                            labels::ROTATE_UPDATE
                        } else {
                            labels::ROTATE_REMOVE
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let row = &mut this.rows[index];
                            row.remove = !row.remove;
                            if row.remove {
                                drop(SecretString::new(take_text(&row.input, window, cx)));
                            }
                            cx.emit(RotationChanged);
                            cx.notify();
                        })),
                ),
            );
            body = body.child(item);
        }
        body
    }
}

fn take_text(input: &Entity<InputState>, window: &mut Window, cx: &mut App) -> String {
    let text = input.read(cx).value().to_string();
    input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
    text
}

fn optional_secret(value: String) -> Option<SecretString> {
    if value.is_empty() {
        None
    } else {
        Some(SecretString::new(value))
    }
}
