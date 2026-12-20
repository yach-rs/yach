//! Shared selection of a build's execution target.

use gpui::{Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Window, div};
use gpui_kit::component::{Selectable as _, button::ButtonVariants as _};
use hades::ticket::BuildChoice;

use crate::components::Button;
use crate::labels::builds as labels;

/// A choice made by the user, independent of persistence or execution.
pub(crate) struct BuildTargetChosen(pub(crate) BuildChoice);

/// Presents only the targets supplied by its owner.
pub(crate) struct BuildTargetChooser {
    machines: Vec<(String, String)>,
    selected: BuildChoice,
    allow_default: bool,
}

impl EventEmitter<BuildTargetChosen> for BuildTargetChooser {}

impl BuildTargetChooser {
    pub(crate) fn new(
        machines: Vec<(String, String)>,
        selected: BuildChoice,
        allow_default: bool,
        _: &mut Context<Self>,
    ) -> Self {
        Self {
            machines,
            selected,
            allow_default,
        }
    }

    pub(crate) fn set_machines(&mut self, machines: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.machines = machines;
        cx.notify();
    }

    fn choose(&mut self, choice: BuildChoice, cx: &mut Context<Self>) {
        self.selected = choice.clone();
        cx.emit(BuildTargetChosen(choice));
        cx.notify();
    }
}

impl Render for BuildTargetChooser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut choices = Vec::new();
        if self.allow_default {
            choices.push((BuildChoice::Default, labels::target_default().to_owned()));
        }
        choices.push((BuildChoice::Local, labels::target_local().to_owned()));
        choices.extend(self.machines.iter().map(|(id, name)| {
            let choice = BuildChoice::Machine { machine_id: id.clone() };
            let label = labels::target_label(&choice, name);
            (choice, label)
        }));

        let mut column = div().flex().flex_col().gap_2();
        for (index, (choice, label)) in choices.into_iter().enumerate() {
            let active = self.selected == choice;
            let button = Button::new(("build-target-choice", index))
                .label(label)
                .selected(active);
            let button = if active { button.primary() } else { button.outline() };
            column = column.child(button.on_click(cx.listener(move |this, _, _, cx| this.choose(choice.clone(), cx))));
        }
        column
    }
}
