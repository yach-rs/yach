use gpui::{
    AnyElement, Context, ImageSource, IntoElement as _, ParentElement as _, SharedUri, Styled as _, Window, div,
};
use gpui_kit::base::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _, input::Textarea};
use hades::user::StickyNoteId;

use super::{Editor, EditorKind, Issue, ListedNote, State, StickyNotes, StickyNotesFlyover, adapters};
use crate::components::Button;
use crate::components::{front_matter, markdown};
use crate::labels::sticky_notes as labels;

impl StickyNotes {
    pub(in super::super) fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<StickyNotesFlyover>,
    ) -> AnyElement {
        let busy = self.write_in_flight || self.editor.is_some() || self.delete_confirm.is_some();
        let top_editor = self
            .editor
            .as_ref()
            .is_some_and(|editor| match editor.kind {
                EditorKind::Add => true,
                EditorKind::Edit(id) => {
                    !matches!(&self.state, State::Ready(notes) if notes.iter().any(|note| note.note.id == id))
                }
            });
        let mut body = div().w_full().min_w_0().flex().flex_col().gap_3().child(
            div().flex().justify_end().child(
                Button::new("sticky-note-add")
                    .label(labels::ADD_NOTE)
                    .ghost()
                    .disabled(busy)
                    .on_click(cx.listener(|view, _, window, cx| view.sticky_notes.open_add(window, cx))),
            ),
        );
        if top_editor && let Some(editor) = &self.editor {
            body = body.child(self.render_editor(editor, cx));
        }
        if self.load_failed {
            body = body.child(read_failure(cx));
        }
        body = match &self.state {
            State::Loading => body.child(labels::LOADING),
            State::Failed => body.child(read_failure(cx)),
            State::Empty => body.child(labels::NOTES_EMPTY),
            State::Ready(notes) => {
                let mut list = div().w_full().min_w_0().flex().flex_col();
                for note in notes {
                    list = list.child(self.render_note(note, busy, cx));
                }
                body.child(list)
            }
        };
        body.into_any_element()
    }

    fn render_editor(&self, editor: &Editor, cx: &mut Context<StickyNotesFlyover>) -> AnyElement {
        let mut body = div().w_full().flex().flex_col().gap_2().child(
            Textarea::new(&editor.input)
                .disabled(self.write_in_flight)
                .w_full(),
        );
        if let Some(issue) = self.issue {
            body = body.child(issue_message(issue, cx));
        }
        body.child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("sticky-note-save")
                        .label(labels::SAVE_NOTE)
                        .primary()
                        .disabled(!self.can_save(cx))
                        .on_click(cx.listener(|view, _, _, cx| view.sticky_notes.save(cx))),
                )
                .child(
                    Button::new("sticky-note-cancel")
                        .label(labels::CANCEL_NOTE)
                        .outline()
                        .disabled(self.write_in_flight)
                        .on_click(cx.listener(|view, _, _, cx| view.sticky_notes.cancel_editor(cx))),
                ),
        )
        .into_any_element()
    }

    fn render_note(&self, listed: &ListedNote, busy: bool, cx: &mut Context<StickyNotesFlyover>) -> AnyElement {
        let note = &listed.note;
        let id = note.id;
        let mut row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border);
        if let Some(editor) = self
            .editor
            .as_ref()
            .filter(|editor| editor.kind == EditorKind::Edit(id))
        {
            return row.child(self.render_editor(editor, cx)).into_any_element();
        }
        let expanded = self.expanded.contains(&id);
        let text = match listed.fold_end {
            Some(end) if !expanded => note.markdown.get(..end).unwrap_or(&note.markdown),
            _ => &note.markdown,
        };
        let mut markdown_id = String::from("sticky-note-markdown-");
        markdown_id.push_str(&id.0.to_string());
        let (map, body) = front_matter::split(text).map_or((None, text), |(map, body)| (Some(map), body));
        row = row.child(front_matter::with_table(
            map,
            None,
            markdown::styled(
                TextView::markdown(markdown_id, body.to_owned())
                    .on_link_click(markdown::open_web_link)
                    .image_source(adapters::safe_image_source as fn(&SharedUri) -> ImageSource),
                None,
            ),
        ));
        if listed.fold_end.is_some() {
            row = row.child(
                div().child(
                    Button::new(("sticky-note-fold", key(id)))
                        .label(if expanded { labels::SHOW_LESS } else { labels::SHOW_MORE })
                        .ghost()
                        .on_click(cx.listener(move |view, _, _, cx| view.sticky_notes.toggle_expanded(id, cx))),
                ),
            );
        }
        if self.delete_confirm == Some(id) {
            row = row.child(self.render_delete_confirm(cx));
        } else {
            row = row.child(note_actions(id, busy, cx));
        }
        row.into_any_element()
    }

    fn render_delete_confirm(&self, cx: &mut Context<StickyNotesFlyover>) -> AnyElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::DELETE_NOTE_CONFIRMATION);
        if let Some(issue) = self.issue {
            body = body.child(issue_message(issue, cx));
        }
        body.child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("sticky-note-confirm-delete")
                        .label(labels::CONFIRM_DELETE_NOTE)
                        .danger()
                        .disabled(self.write_in_flight)
                        .on_click(cx.listener(|view, _, _, cx| view.sticky_notes.confirm_delete(cx))),
                )
                .child(
                    Button::new("sticky-note-cancel-delete")
                        .label(labels::CANCEL_DELETE_NOTE)
                        .ghost()
                        .disabled(self.write_in_flight)
                        .on_click(cx.listener(|view, _, _, cx| view.sticky_notes.cancel_delete(cx))),
                ),
        )
        .into_any_element()
    }
}

fn key(id: StickyNoteId) -> usize {
    usize::try_from(id.0).unwrap_or_default()
}

fn note_actions(id: StickyNoteId, busy: bool, cx: &mut Context<StickyNotesFlyover>) -> AnyElement {
    div()
        .flex()
        .gap_2()
        .child(
            Button::new(("sticky-note-edit", key(id)))
                .label(labels::EDIT_NOTE)
                .ghost()
                .disabled(busy)
                .on_click(cx.listener(move |view, _, window, cx| view.sticky_notes.open_edit(id, window, cx))),
        )
        .child(
            Button::new(("sticky-note-delete", key(id)))
                .label(labels::DELETE_NOTE)
                .ghost()
                .disabled(busy)
                .on_click(cx.listener(move |view, _, _, cx| view.sticky_notes.request_delete(id, cx))),
        )
        .into_any_element()
}

fn read_failure(cx: &mut Context<StickyNotesFlyover>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_color(cx.theme().danger)
                .child(labels::NOTES_READ_FAILED),
        )
        .child(
            Button::new("sticky-notes-retry")
                .label(labels::RETRY)
                .outline()
                .on_click(cx.listener(|view, _, _, cx| view.sticky_notes.retry(cx))),
        )
        .into_any_element()
}

fn issue_message(issue: Issue, cx: &Context<StickyNotesFlyover>) -> AnyElement {
    let message = match issue {
        Issue::SaveFailed => labels::NOTE_SAVE_FAILED,
        Issue::DeleteFailed => labels::NOTE_DELETE_FAILED,
        Issue::NotFound => labels::NOTE_NOT_FOUND,
    };
    div()
        .text_color(cx.theme().danger)
        .child(message)
        .into_any_element()
}
