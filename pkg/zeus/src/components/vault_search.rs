//! Shared, scoped vault search.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _};
use kea::VaultKnowledge;
use tokio::task::JoinHandle;

use crate::components::{Button, Input, InputEvent, InputState};
use crate::labels::files_reading as labels;

pub(crate) type SearchVault =
    Rc<dyn Fn(String, Option<(String, String)>) -> JoinHandle<Result<Vec<VaultKnowledge>, ()>>>;

/// What the reader should mark after opening a search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VaultMatch {
    Text(String),
    FrontMatter(String),
}

pub(crate) enum VaultSearchEvent {
    Chosen { path: String, matching: VaultMatch },
    Cleared,
}

impl EventEmitter<VaultSearchEvent> for VaultSearch {}

enum SearchState {
    Idle,
    Loading,
    Failed,
    Ready(Vec<VaultKnowledge>),
}

/// One search control and its results, usable with either vault scope.
pub(crate) struct VaultSearch {
    search_vault: SearchVault,
    input: Entity<InputState>,
    state: SearchState,
    generation: u64,
    disabled: bool,
    key: Option<String>,
    _input_events: Subscription,
}

impl VaultSearch {
    pub(crate) fn new(search_vault: SearchVault, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::SEARCH));
        let input_events = cx.subscribe_in(&input, window, |view: &mut Self, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                if view.key.is_none() {
                    let text = view.input.read(cx).value().to_string();
                    if let Some((key, value)) = front_matter(&text) {
                        view.key = Some(key);
                        view.input
                            .update(cx, |input, cx| input.set_value(value, window, cx));
                    }
                }
                view.search(cx);
            }
        });
        Self {
            search_vault,
            input,
            state: SearchState::Idle,
            generation: 0,
            disabled: false,
            key: None,
            _input_events: input_events,
        }
    }

    pub(crate) fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled == disabled {
            return;
        }
        self.disabled = disabled;
        if disabled {
            self.generation = self.generation.wrapping_add(1);
            self.state = SearchState::Idle;
            cx.emit(VaultSearchEvent::Cleared);
        } else {
            self.search(cx);
        }
        cx.notify();
    }

    pub(crate) fn is_active(&self) -> bool {
        !matches!(self.state, SearchState::Idle)
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() || self.disabled {
            self.state = SearchState::Idle;
            cx.emit(VaultSearchEvent::Cleared);
            cx.notify();
            return;
        }
        self.state = SearchState::Loading;
        let field = self.key.as_ref().map(|key| (key.clone(), query.clone()));
        let task = (self.search_vault)(query, field);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.state = match result {
                    Ok(Ok(hits)) => SearchState::Ready(hits),
                    _ => SearchState::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn render_input(&self, cx: &mut Context<Self>) -> Input {
        let text = self.input.read(cx).value().to_string();
        let mut input = Input::new(&self.input).disabled(self.disabled);
        if let Some(key) = &self.key {
            input = input.prefix(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .bg(cx.theme().secondary)
                    .child([key.as_str(), ":"].concat()),
            );
        }
        if !text.is_empty() || self.key.is_some() {
            input = input.suffix(
                Button::new("vault-search-clear")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .accessibility_label(labels::SEARCH_CLEAR)
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        view.key = None;
                        view.search(cx);
                    })),
            );
        }
        input
    }

    pub(crate) fn render_results(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().w_full().min_w_0();
        let query = self.input.read(cx).value().trim().to_owned();
        let field = self.key.as_ref().map(|key| (key.clone(), query.clone()));
        match &self.state {
            SearchState::Idle => {}
            SearchState::Loading => list = list.child(note(labels::SEARCH_LOADING, cx)),
            SearchState::Failed => {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .child(note(labels::SEARCH_FAILED, cx))
                        .child(
                            Button::new("vault-search-retry")
                                .ghost()
                                .xsmall()
                                .label(labels::RETRY)
                                .on_click(cx.listener(|view, _, _, cx| view.search(cx))),
                        ),
                );
            }
            SearchState::Ready(hits) if hits.is_empty() => list = list.child(note(labels::SEARCH_EMPTY, cx)),
            SearchState::Ready(hits) => {
                for (index, hit) in hits.iter().enumerate() {
                    let path = hit.backend_id.clone();
                    let (folder, name) = hit.path.rsplit_once('/').unwrap_or(("", hit.path.as_str()));
                    let detail = if let Some((key, value)) = &field {
                        [key.as_str(), ": ", value.as_str(), " · ", folder].concat()
                    } else {
                        folder.to_owned()
                    };
                    let matching = field.as_ref().map_or_else(
                        || VaultMatch::Text(query.clone()),
                        |(key, _)| VaultMatch::FrontMatter(key.clone()),
                    );
                    let snippet = hit
                        .content
                        .lines()
                        .find(|line| {
                            query
                                .split_whitespace()
                                .any(|word| line.to_lowercase().contains(&word.to_lowercase()))
                        })
                        .unwrap_or("")
                        .to_owned();
                    let mut row = div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_w_0()
                        .child(div().truncate().child(name.to_owned()))
                        .child(note(detail, cx).truncate());
                    if field.is_none() && !snippet.is_empty() {
                        row = row.child(marked_line(&snippet, &query, cx));
                    }
                    let active = cx.theme().list_active;
                    list = list.child(
                        div()
                            .id(("vault-search-result", index))
                            .focusable()
                            .tab_stop(true)
                            .w_full()
                            .min_w_0()
                            .flex_none()
                            .px_2()
                            .py_1()
                            .cursor_pointer()
                            .hover(move |style| style.bg(active))
                            .focus(move |style| style.bg(active))
                            .child(row)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(VaultSearchEvent::Chosen {
                                    path: path.clone(),
                                    matching: matching.clone(),
                                })
                            })),
                    );
                }
            }
        }
        list
    }
}

impl Render for VaultSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(self.render_input(cx))
            .child(self.render_results(cx))
    }
}

fn front_matter(query: &str) -> Option<(String, String)> {
    let (key, value) = query.split_once(':')?;
    if key.len() < 2 || !key.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let letters = value
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    if letters < 2 {
        return None;
    }
    Some((key.to_owned(), value.to_owned()))
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn marked_line(line: &str, query: &str, cx: &App) -> Div {
    let mut row = div().flex().w_full().min_w_0().overflow_hidden().text_xs();
    for word in line.split_whitespace() {
        let matched = query
            .split_whitespace()
            .any(|part| word.to_lowercase().contains(&part.to_lowercase()));
        row = row.child(
            div()
                .flex_none()
                .when(matched, |word| word.font_weight(FontWeight::BOLD))
                .text_color(cx.theme().muted_foreground)
                .child([word, " "].concat()),
        );
    }
    row
}
