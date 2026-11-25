use gpui::{
    AppContext as _, Context, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, rems,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};
use kea::{
    SearchKnowledgeInput, SearchMode, VaultKnowledgeFilters, VaultSearchKnowledgeRequest, dispatch_search_knowledge,
};
use serde_json::Value;

use super::{VaultSearchResult, WorkshopContext, chips, note, panel};
use crate::application::theme::mono_text;
use crate::components::{Button, Input, InputState};
use crate::labels::workshop as labels;

impl WorkshopContext {
    fn search_knowledge(&mut self, cx: &mut Context<Self>) {
        let (Some(domains), Some(input)) = (self.domains.clone(), self.search_input.as_ref()) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        let mode = self.search_mode;
        let mut filters = VaultKnowledgeFilters::default();
        if mode == SearchMode::FrontMatter {
            let Some((key, value)) = text.split_once('=') else {
                self.search_results = Some(vec![VaultSearchResult {
                    vault_label: labels::CONTEXT_SEARCH_INVALID.to_owned(),
                    hits: Some(Vec::new()),
                }]);
                cx.notify();
                return;
            };
            let mut map = serde_json::Map::new();
            map.insert(key.trim().to_owned(), Value::String(value.trim().to_owned()));
            filters.frontmatter = Some(map);
        }
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        self.search_results = None;
        let mut vaults = vec![(labels::CONTEXT_PERSONAL.to_owned(), None)];
        vaults.extend(
            self.projects
                .iter()
                .map(|(id, name)| (name.clone(), Some(id.clone()))),
        );
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let mut results = Vec::new();
            for (label, vault) in vaults {
                let request = VaultSearchKnowledgeRequest {
                    query: if mode == SearchMode::FrontMatter {
                        String::new()
                    } else {
                        text.clone()
                    },
                    filters: filters.clone(),
                    limit: 100,
                };
                let found = dispatch_search_knowledge(&requests, SearchKnowledgeInput { vault, mode, request })
                    .await
                    .ok()
                    .map(|output| {
                        output
                            .0
                            .results
                            .into_iter()
                            .map(|result| result.knowledge.path)
                            .collect()
                    });
                results.push(VaultSearchResult {
                    vault_label: label,
                    hits: found,
                });
            }
            results
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.search_generation == generation {
                    view.search_results = result.ok();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The bar's own control: opens the cross-vault search strip, or closes it and clears its results.
    pub(super) fn render_search_toggle(&self, cx: &mut Context<Self>) -> Button {
        let open = self.search_input.is_some();
        Button::new("workshop-context-open-search")
            .label(if open {
                labels::CONTEXT_SEARCH_CLOSE
            } else {
                labels::CONTEXT_SEARCH
            })
            .outline()
            .small()
            .selected(open)
            .on_click(cx.listener(|view, _, window, cx| {
                if view.search_input.take().is_none() {
                    view.search_input =
                        Some(cx.new(|cx| InputState::new(window, cx).placeholder(labels::CONTEXT_SEARCH)));
                } else {
                    view.search_generation = view.search_generation.wrapping_add(1);
                    view.search_results = None;
                }
                cx.notify();
            }))
    }

    /// The cross-vault search strip under the section bar, with its results grouped by vault.
    pub(super) fn render_search(&self, cx: &mut Context<Self>) -> gpui::Div {
        let Some(input) = &self.search_input else {
            return div();
        };
        let mut modes = chips();
        for (id, label, mode) in [
            (
                "workshop-similarity",
                labels::CONTEXT_SEARCH_SIMILARITY,
                SearchMode::Similarity,
            ),
            (
                "workshop-front-matter",
                labels::CONTEXT_SEARCH_FRONT_MATTER,
                SearchMode::FrontMatter,
            ),
            (
                "workshop-full-text",
                labels::CONTEXT_SEARCH_FULL_TEXT,
                SearchMode::FullText,
            ),
        ] {
            modes = modes.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .selected(self.search_mode == mode)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.search_mode = mode;
                        view.search_generation = view.search_generation.wrapping_add(1);
                        view.search_results = None;
                        cx.notify();
                    })),
            );
        }
        let description = match self.search_mode {
            SearchMode::Similarity => labels::CONTEXT_SEARCH_SIMILARITY_HELP,
            SearchMode::FrontMatter => labels::CONTEXT_SEARCH_FRONT_MATTER_HELP,
            SearchMode::FullText => labels::CONTEXT_SEARCH_FULL_TEXT_HELP,
        };
        let mut strip = panel(cx).mb_4().child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(Input::new(input)))
                        .child(
                            Button::new("workshop-context-search")
                                .label(labels::CONTEXT_SEARCH)
                                .outline()
                                .small()
                                .on_click(cx.listener(|view, _, _, cx| view.search_knowledge(cx))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(modes)
                        .child(note(description, cx)),
                ),
        );
        if let Some(results) = &self.search_results {
            let mut list = div()
                .id("workshop-context-search-results")
                .max_h(rems(18.0))
                .overflow_y_scroll();
            for result in results {
                let mut block = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(result.vault_label.clone()),
                    );
                block = match &result.hits {
                    Some(paths) if paths.is_empty() => block.child(note(labels::CONTEXT_SEARCH_EMPTY, cx)),
                    Some(paths) => block.children(
                        paths
                            .iter()
                            .map(|path| div().text_sm().truncate().child(mono_text(path.clone()))),
                    ),
                    None => block.child(note(labels::CONTEXT_SEARCH_UNAVAILABLE, cx)),
                };
                list = list.child(block);
            }
            strip = strip.child(list);
        }
        strip
    }
}
