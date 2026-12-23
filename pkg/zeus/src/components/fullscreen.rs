//! The fullscreen viewer frame shared by Chat and workbook galleries.

use gpui::{
    AnyElement, Context, Div, EventEmitter, FocusHandle, InteractiveElement as _, KeyDownEvent, ParentElement as _,
    Styled as _, Window, div,
};

use gpui_kit::component::IconName;

use crate::components::Button;
use crate::labels::chat as labels;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FullscreenEvent {
    Close,
}

pub(crate) struct FullscreenFrame {
    focus: FocusHandle,
    focus_on_first_render: bool,
}

impl FullscreenFrame {
    pub(crate) fn new<V: 'static>(cx: &mut Context<V>) -> Self {
        Self {
            focus: cx.focus_handle(),
            focus_on_first_render: true,
        }
    }

    pub(crate) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(crate) fn render<V: EventEmitter<FullscreenEvent> + 'static>(
        &mut self,
        controls: Option<AnyElement>,
        actions: Option<AnyElement>,
        content: AnyElement,
        footer: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Div {
        if std::mem::take(&mut self.focus_on_first_render) {
            let focus = self.focus.clone();
            cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(FullscreenEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(controls)
                    .child(div().flex_1())
                    .children(actions)
                    .child(
                        Button::new("chat-fullscreen-close")
                            .icon(IconName::Close)
                            .label(labels::CLOSE_PANEL)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FullscreenEvent::Close))),
                    ),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().child(content))
            .children(footer)
    }
}
