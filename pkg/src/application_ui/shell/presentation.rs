use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, div, px};
use gpui_kit::component::button::ButtonVariants as _;

use super::view::{FirstTouchScreen, YachUserInterface};
use super::workspace::Workspace;
use crate::application_ui::labels::first_touch;
use crate::application_ui::labels::tickets_ui as labels;
use crate::application_ui::{components::Button, labels::shortcuts};

impl YachUserInterface {
    pub(super) fn workspace_view(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.first_touch != FirstTouchScreen::Finished {
            return match self.first_touch {
                FirstTouchScreen::Checking => div().child(first_touch::CHECKING).into_any_element(),
                FirstTouchScreen::Failed => div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(12.0))
                    .child(first_touch::LOAD_FAILED)
                    .when_some(self.first_touch_error.clone(), |row, error| row.child(error))
                    .child(
                        Button::new("first-touch-load-retry")
                            .text()
                            .label(shortcuts::RETRY)
                            .rounded(px(2.0))
                            .min_h(px(32.0))
                            .on_click(cx.listener(|this, _, _, cx| this.retry_first_touch(cx))),
                    )
                    .child(
                        Button::new("first-touch-provider-change")
                            .text()
                            .label(first_touch::CHANGE_PROVIDER)
                            .rounded(px(2.0))
                            .min_h(px(32.0))
                            .on_click(cx.listener(|this, _, _, cx| this.return_to_provider_setup(cx))),
                    )
                    .into_any_element(),
                FirstTouchScreen::Provider => div()
                    .when_some(self.provider_screen.clone(), |el, view| el.child(view))
                    .when(self.provider_screen.is_none(), |el| {
                        el.child(first_touch::PROVIDER_PENDING)
                    })
                    .into_any_element(),
                FirstTouchScreen::Passphrase => div()
                    .when_some(self.passphrase_screen.clone(), |el, view| el.child(view))
                    .when(self.passphrase_screen.is_none(), |el| {
                        el.child(first_touch::PASSPHRASE_PENDING)
                    })
                    .into_any_element(),
                FirstTouchScreen::Welcome => div()
                    .when_some(self.welcome_screen.clone(), |el, view| el.child(view))
                    .when(self.welcome_screen.is_none(), |el| {
                        el.child(first_touch::WELCOME_PENDING)
                    })
                    .into_any_element(),
                FirstTouchScreen::Finished => unreachable!(),
            };
        }
        div()
            .size_full()
            .debug_selector(|| "yach-retained-workspace".to_owned())
            .child(match self.workspace {
                Workspace::Dashboard => div()
                    .size_full()
                    .child(self.delivery.clone())
                    .into_any_element(),
                Workspace::Chat => div()
                    .size_full()
                    .when_some(self.chat.clone(), |this, chat| this.child(chat))
                    .into_any_element(),
                Workspace::Project => div()
                    .size_full()
                    .when_some(self.project_view.clone(), |this, page| this.child(page))
                    .into_any_element(),
                Workspace::Ticket => div()
                    .size_full()
                    .when_some(self.ticket_page.clone(), |this, page| this.child(page))
                    .when(self.ticket_page.is_none(), |this| this.child(labels::NO_TICKET))
                    .into_any_element(),
                Workspace::Welcome => div().into_any_element(),
            })
            .into_any_element()
    }
}
