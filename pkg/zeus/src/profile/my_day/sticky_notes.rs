mod adapters;
mod folding;
mod view;

use std::collections::HashSet;

use gpui::{AppContext as _, Context, Entity, Focusable as _, Subscription, Window};
use gpui_kit::component::input::TextareaState;
use hades::user::{
    CreateStickyNote, CreateStickyNoteInput, DeleteStickyNoteInput, ListStickyNotesInput, StickyNote, StickyNoteId,
    UpdateStickyNote, UpdateStickyNoteInput, UserError, dispatch_create_sticky_note, dispatch_delete_sticky_note,
    dispatch_list_sticky_notes, dispatch_update_sticky_note,
};

use self::folding::{NoteFold, fold_note};
use super::MyDay;
use crate::application::shell::services::DomainServices;

#[derive(Default)]
struct Reads {
    epoch: u64,
    in_flight: bool,
    dirty: bool,
    selected: bool,
}

impl Reads {
    fn select(&mut self, selected: bool) -> Option<u64> {
        self.selected = selected;
        if selected {
            self.request()
        } else {
            self.dirty = false;
            None
        }
    }

    fn request(&mut self) -> Option<u64> {
        if !self.selected {
            return None;
        }
        if self.in_flight {
            self.dirty = true;
            return None;
        }
        self.in_flight = true;
        Some(self.epoch)
    }

    fn advance(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn complete(&mut self, epoch: u64) -> (bool, Option<u64>) {
        self.in_flight = false;
        let publish = epoch == self.epoch;
        let dirty = std::mem::take(&mut self.dirty);
        let next = if dirty { self.request() } else { None };
        (publish, next)
    }
}

struct ListedNote {
    note: StickyNote,
    fold_end: Option<usize>,
}

enum State {
    Loading,
    Failed,
    Empty,
    Ready(Vec<ListedNote>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorKind {
    Add,
    Edit(StickyNoteId),
}

struct Editor {
    kind: EditorKind,
    input: Entity<TextareaState>,
    _subscription: Subscription,
}

#[derive(Clone, Copy)]
enum Issue {
    SaveFailed,
    DeleteFailed,
    NotFound,
}

/// Retained notes state; My Day owns the selection and the GPUI context.
pub(super) struct StickyNotes {
    domains: DomainServices,
    state: State,
    reads: Reads,
    load_failed: bool,
    editor: Option<Editor>,
    write_in_flight: bool,
    expanded: HashSet<StickyNoteId>,
    delete_confirm: Option<StickyNoteId>,
    issue: Option<Issue>,
}

impl StickyNotes {
    pub(super) fn new(domains: DomainServices, _cx: &mut Context<MyDay>) -> Self {
        Self {
            domains,
            state: State::Loading,
            reads: Reads::default(),
            load_failed: false,
            editor: None,
            write_in_flight: false,
            expanded: HashSet::new(),
            delete_confirm: None,
            issue: None,
        }
    }

    pub(super) fn set_notes_selected(&mut self, selected: bool, cx: &mut Context<MyDay>) {
        if let Some(epoch) = self.reads.select(selected) {
            self.start_read(epoch, cx);
        }
    }

    pub(super) fn request_refresh(&mut self, cx: &mut Context<MyDay>) {
        if let Some(epoch) = self.reads.request() {
            self.start_read(epoch, cx);
        }
    }

    fn start_read(&mut self, epoch: u64, cx: &mut Context<MyDay>) {
        if matches!(self.state, State::Failed) {
            self.state = State::Loading;
        }
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_list_sticky_notes(&requests, ListStickyNotesInput {})
                .await
                .map(|output| {
                    output
                        .notes
                        .into_iter()
                        .map(|note| {
                            let fold_end = match fold_note(&note.markdown) {
                                NoteFold::Folded(excerpt) => Some(excerpt.len()),
                                NoteFold::Full => None,
                            };
                            ListedNote { note, fold_end }
                        })
                        .collect()
                })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                let notes = &mut view.sticky_notes;
                let (publish, next) = notes.reads.complete(epoch);
                if publish {
                    match result {
                        Ok(Ok(listed)) => notes.publish(listed),
                        _ => notes.read_failed(),
                    }
                }
                if let Some(epoch) = next {
                    notes.start_read(epoch, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn publish(&mut self, notes: Vec<ListedNote>) {
        self.expanded
            .retain(|id| notes.iter().any(|note| note.note.id == *id));
        if self
            .delete_confirm
            .is_some_and(|id| !notes.iter().any(|note| note.note.id == id))
        {
            self.delete_confirm = None;
        }
        self.load_failed = false;
        self.state = if notes.is_empty() {
            State::Empty
        } else {
            State::Ready(notes)
        };
    }

    fn read_failed(&mut self) {
        if matches!(self.state, State::Empty | State::Ready(_)) {
            self.load_failed = true;
        } else {
            self.state = State::Failed;
        }
    }

    fn open_editor(&mut self, kind: EditorKind, text: String, window: &mut Window, cx: &mut Context<MyDay>) {
        if self.write_in_flight || self.editor.is_some() || self.delete_confirm.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).rows(4);
            input.set_value(text, window, cx);
            input
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        let subscription = cx.observe(&input, |_, _, cx| cx.notify());
        self.editor = Some(Editor {
            kind,
            input,
            _subscription: subscription,
        });
        self.issue = None;
        cx.notify();
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<MyDay>) {
        self.open_editor(EditorKind::Add, String::new(), window, cx);
    }

    fn open_edit(&mut self, id: StickyNoteId, window: &mut Window, cx: &mut Context<MyDay>) {
        let State::Ready(notes) = &self.state else {
            return;
        };
        let Some(note) = notes.iter().find(|note| note.note.id == id) else {
            return;
        };
        self.open_editor(EditorKind::Edit(id), note.note.markdown.clone(), window, cx);
    }

    fn cancel_editor(&mut self, cx: &mut Context<MyDay>) {
        if !self.write_in_flight {
            self.editor = None;
            self.issue = None;
            cx.notify();
        }
    }

    fn can_save(&self, cx: &Context<MyDay>) -> bool {
        !self.write_in_flight
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| !editor.input.read(cx).value().trim().is_empty())
    }

    fn save(&mut self, cx: &mut Context<MyDay>) {
        if !self.can_save(cx) {
            return;
        }
        let Some(editor) = &self.editor else {
            return;
        };
        let kind = editor.kind;
        let markdown = editor.input.read(cx).value().to_string();
        let requests = self.domains.requests.clone();
        self.write_in_flight = true;
        self.issue = None;
        let task = self.domains.runtime.spawn(async move {
            match kind {
                EditorKind::Add => dispatch_create_sticky_note(
                    &requests,
                    CreateStickyNoteInput {
                        note: CreateStickyNote { markdown },
                    },
                )
                .await
                .map(|_| ()),
                EditorKind::Edit(id) => dispatch_update_sticky_note(
                    &requests,
                    UpdateStickyNoteInput {
                        note: UpdateStickyNote { id, markdown },
                    },
                )
                .await
                .map(|_| ()),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.sticky_notes
                    .finish_write(result.unwrap_or(Err(UserError::ChannelReceive)), false, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn request_delete(&mut self, id: StickyNoteId, cx: &mut Context<MyDay>) {
        if self.write_in_flight || self.editor.is_some() || self.delete_confirm.is_some() {
            return;
        }
        if !matches!(&self.state, State::Ready(notes) if notes.iter().any(|note| note.note.id == id)) {
            return;
        }
        self.delete_confirm = Some(id);
        self.issue = None;
        cx.notify();
    }

    fn cancel_delete(&mut self, cx: &mut Context<MyDay>) {
        if !self.write_in_flight {
            self.delete_confirm = None;
            self.issue = None;
            cx.notify();
        }
    }

    fn confirm_delete(&mut self, cx: &mut Context<MyDay>) {
        if self.write_in_flight {
            return;
        }
        let Some(id) = self.delete_confirm else {
            return;
        };
        self.write_in_flight = true;
        self.issue = None;
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_delete_sticky_note(&requests, DeleteStickyNoteInput { id })
                .await
                .map(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.sticky_notes
                    .finish_write(result.unwrap_or(Err(UserError::ChannelReceive)), true, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_write(&mut self, result: Result<(), UserError>, deleting: bool, cx: &mut Context<MyDay>) {
        self.write_in_flight = false;
        match result {
            Ok(()) => {
                self.editor = None;
                self.delete_confirm = None;
                self.issue = None;
                self.reads.advance();
                self.request_refresh(cx);
            }
            Err(UserError::StickyNoteNotFound) => {
                self.issue = Some(Issue::NotFound);
                self.reads.advance();
                self.request_refresh(cx);
            }
            Err(_) => {
                self.issue = Some(if deleting {
                    Issue::DeleteFailed
                } else {
                    Issue::SaveFailed
                })
            }
        }
        cx.notify();
    }

    fn toggle_expanded(&mut self, id: StickyNoteId, cx: &mut Context<MyDay>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<MyDay>) {
        self.request_refresh(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::Reads;

    #[test]
    fn requests_coalesce_and_drain_once() {
        let mut reads = Reads::default();
        assert_eq!(reads.request(), None);
        assert_eq!(reads.select(true), Some(0));
        assert_eq!(reads.request(), None);
        assert_eq!(reads.request(), None);
        assert_eq!(reads.complete(0), (true, Some(0)));
        assert_eq!(reads.complete(0), (true, None));
    }

    #[test]
    fn mutation_discards_stale_result_and_drains() {
        let mut reads = Reads::default();
        assert_eq!(reads.select(true), Some(0));
        reads.advance();
        assert_eq!(reads.request(), None);
        assert_eq!(reads.complete(0), (false, Some(1)));
        assert_eq!(reads.complete(1), (true, None));
    }

    #[test]
    fn deselection_drops_dirty_but_cleans_up_and_reentry_reads() {
        let mut reads = Reads::default();
        assert_eq!(reads.select(true), Some(0));
        reads.advance();
        assert_eq!(reads.request(), None);
        assert_eq!(reads.select(false), None);
        assert_eq!(reads.request(), None);
        assert_eq!(reads.complete(0), (false, None));
        assert_eq!(reads.select(true), Some(1));
        assert_eq!(reads.complete(1), (true, None));
    }

    #[test]
    fn reentry_while_in_flight_queues_a_read() {
        let mut reads = Reads::default();
        assert_eq!(reads.select(true), Some(0));
        reads.select(false);
        assert_eq!(reads.select(true), None);
        assert_eq!(reads.complete(0), (true, Some(0)));
    }
}
