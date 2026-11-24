use gpui::{AppContext as _, Context, ParentElement as _, Styled as _, div};
use gpui_kit::component::{Selectable as _, Sizable as _};
use kea::{
    SearchKnowledgeInput, SearchMode, VaultKnowledgeFilters, VaultSearchKnowledgeRequest, dispatch_search_knowledge,
};
use serde_json::Value;

use super::{VaultSearchResult, WorkshopContext};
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

    pub(super) fn render_search(&self, cx: &mut Context<Self>) -> gpui::Div {
        let Some(input) = &self.search_input else {
            return div().child(
                Button::new("workshop-context-open-search")
                    .label(labels::CONTEXT_SEARCH)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.search_input =
                            Some(cx.new(|cx| InputState::new(window, cx).placeholder(labels::CONTEXT_SEARCH)));
                        cx.notify();
                    })),
            );
        };
        let mut modes = div().flex().gap_2();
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
                    .outline()
                    .small()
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
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(modes)
            .child(description)
            .child(
                div().flex().gap_2().child(Input::new(input)).child(
                    Button::new("workshop-context-search")
                        .label(labels::CONTEXT_SEARCH)
                        .outline()
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| view.search_knowledge(cx))),
                ),
            )
    }

    pub(super) fn render_search_results(&self) -> gpui::Div {
        let mut body = div().flex().flex_col().gap_1();
        if let Some(results) = &self.search_results {
            for result in results {
                body = body.child(result.vault_label.clone());
                match &result.hits {
                    Some(paths) => {
                        for path in paths {
                            body = body.child(path.clone());
                        }
                    }
                    None => body = body.child(labels::CONTEXT_SEARCH_UNAVAILABLE),
                }
            }
        }
        body
    }
}
