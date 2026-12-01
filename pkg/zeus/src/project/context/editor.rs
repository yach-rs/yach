//! Draft state for the project workbook editor.

use gpui::{AppContext as _, Context, Entity, Subscription, Window};
use hades::project::{Workbook, WorkbookFileRef};
use uuid::Uuid;

use crate::components::InputState;
use crate::components::library::IconTone;
use crate::labels::agent_load as labels;

pub(super) struct Draft {
    pub(super) id: Option<Uuid>,
    pub(super) name: Entity<InputState>,
    pub(super) description: Entity<InputState>,
    pub(super) files: Vec<WorkbookFileRef>,
    pub(super) hue: IconTone,
    pub(super) _subscriptions: [Subscription; 2],
}

impl Draft {
    pub(super) fn new<V: 'static>(
        workbook: Option<&Workbook>,
        hue: IconTone,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(labels::NAME);
            if let Some(workbook) = workbook {
                input.set_value(workbook.name.clone(), window, cx);
            }
            input
        });
        let description = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(labels::DESCRIPTION);
            if let Some(workbook) = workbook {
                input.set_value(workbook.description.clone(), window, cx);
            }
            input
        });
        let subscriptions = [
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.observe(&description, |_, _, cx| cx.notify()),
        ];
        Self {
            id: workbook.map(|workbook| workbook.id),
            name,
            description,
            files: workbook
                .map(|workbook| {
                    workbook
                        .files
                        .iter()
                        .map(|file| file.file.clone())
                        .collect()
                })
                .unwrap_or_default(),
            hue,
            _subscriptions: subscriptions,
        }
    }
}
