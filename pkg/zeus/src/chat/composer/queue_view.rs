use gpui::{Context, IntoElement, ParentElement as _, Styled as _, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Textarea, TextareaState},
    tooltip::Tooltip,
};

use super::Composer;
use {crate::components::Button, crate::labels::chat as labels};

impl Composer {
    fn start_queue_edit(&mut self, id: u64, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(1, 7);
            state.set_value(text, window, cx);
            state
        });
        self.queue_editor = Some((id, editor));
        cx.notify();
    }

    pub(super) fn render_queue(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.pending_rows();
        let mut panel = div().flex().flex_col().gap_2();
        if rows.is_empty() {
            return panel;
        }
        panel = panel.child(labels::queued_count(rows.len()));
        for (id, text, claimed) in rows {
            let mut row = div().flex().flex_col().gap_1();
            if let Some((_, editor)) = self
                .queue_editor
                .as_ref()
                .filter(|(editing, _)| *editing == id && !claimed)
            {
                let editor = editor.clone();
                let save_editor = editor.clone();
                row = row
                    .child(
                        Textarea::new(&editor)
                            .aria_label(labels::QUEUE_EDITOR)
                            .w_full(),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new(queue_id("save", id))
                                    .label(labels::QUEUE_SAVE)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let text = save_editor.read(cx).value().to_string();
                                        if this.edit_pending(id, text, cx) {
                                            this.queue_editor = None;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(queue_id("cancel", id))
                                    .label(labels::QUEUE_CANCEL)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.queue_editor = None;
                                        cx.notify();
                                    })),
                            ),
                    );
            } else {
                let preview = text.clone();
                row = div()
                    .flex()
                    .items_center()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .px_2()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .id(queue_id("preview", id))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .tooltip(move |window, cx| Tooltip::new(preview.clone()).build(window, cx))
                            .child(text.clone()),
                    );
                if !claimed {
                    row = row.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap_2()
                            .child(
                                Button::new(queue_id("send", id))
                                    .label(labels::QUEUE_SEND_NOW)
                                    .ghost()
                                    .small()
                                    .min_h(px(32.0))
                                    .disabled(self.read_only || self.disconnected)
                                    .on_click(cx.listener(move |this, _, _, cx| this.send_now(id, cx))),
                            )
                            .child(
                                Button::new(queue_id("edit", id))
                                    .label(labels::QUEUE_EDIT)
                                    .ghost()
                                    .small()
                                    .min_h(px(32.0))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_queue_edit(id, text.clone(), window, cx)
                                    })),
                            )
                            .child(
                                Button::new(queue_id("delete", id))
                                    .label(labels::QUEUE_DELETE)
                                    .ghost()
                                    .small()
                                    .min_h(px(32.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_pending(id, cx);
                                    })),
                            ),
                    );
                }
            }
            panel = panel.child(row);
        }
        panel
    }
}

fn queue_id(action: &str, id: u64) -> String {
    let mut key = String::from("chat-queue-");
    key.push_str(action);
    key.push(':');
    key.push_str(&id.to_string());
    key
}
