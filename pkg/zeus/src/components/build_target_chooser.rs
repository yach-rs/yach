//! Shared selection of a build's execution target.

use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use hades::ticket::BuildChoice;

use crate::components::library;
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

    pub(crate) fn selected(&self) -> &BuildChoice {
        &self.selected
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
            (choice, name.clone())
        }));

        let current = choices
            .iter()
            .position(|(choice, _)| *choice == self.selected);
        let (targets, names): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
        div()
            .id("build-target-scroll")
            .min_w_0()
            .overflow_x_scroll()
            .child(library::segmented(
                "build-target-choice",
                names.into_iter().map(Into::into),
                current,
                false,
                cx.listener(move |this, index: &usize, _, cx| {
                    if let Some(choice) = targets.get(*index) {
                        this.choose(choice.clone(), cx);
                    }
                }),
            ))
    }
}
