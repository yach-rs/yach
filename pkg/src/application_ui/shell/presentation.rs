use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, div};

use super::view::YachUserInterface;
use super::workspace::Workspace;

impl YachUserInterface {
    pub(super) fn workspace_view(&self) -> AnyElement {
        div()
            .size_full()
            .debug_selector(|| "yach-retained-workspace".to_owned())
            .child(match self.workspace {
                Workspace::Delivery => div()
                    .size_full()
                    .child(self.delivery.clone())
                    .into_any_element(),
                Workspace::Chat => div()
                    .size_full()
                    .when_some(self.chat.clone(), |this, chat| this.child(chat))
                    .into_any_element(),
            })
            .into_any_element()
    }
}
