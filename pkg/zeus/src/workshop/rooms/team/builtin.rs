use aves::bus::BusRpcContext;
use gpui::{
    AnyWindowHandle, AppContext as _, Context, Div, Entity, ParentElement as _, Styled as _, Window, div, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    input::{Editor, EditorState},
};
use serde::Deserialize;
use serde_json::{from_value, json};

use crate::workshop::WorkshopPage;
use hades::utils::agents;
use {crate::components::Button, crate::components::library, crate::labels::workshop as labels};

use super::library::{EntryKind, EntryOrigin, LibraryEntry};
use super::markdown::{parse_markdown, without_frontmatter};
use super::{TeamError, dispatch};

#[derive(Default)]
pub(super) struct BuiltinState {
    pub(super) provider: Option<String>,
    pub(super) providers: Vec<String>,
    entries: Vec<(EntryKind, String, String)>,
    installations: Vec<(String, EntryKind, String)>,
    selected_entry: Option<(EntryKind, String)>,
    generation: u64,
    loading: bool,
    failed: bool,
    input: Option<Entity<EditorState>>,
    window: Option<AnyWindowHandle>,
    saving: bool,
    write_failed: bool,
    error: Option<TeamError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    provider_name: String,
}
#[derive(Deserialize)]
struct Providers {
    providers: Vec<Provider>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claim {
    provider_name: String,
    asset_id: String,
    provider_installed: bool,
    definition_present: bool,
}
#[derive(Deserialize)]
struct Claims {
    agents: Vec<Claim>,
    skills: Vec<Claim>,
}
#[derive(Deserialize)]
struct Instructions {
    instructions: String,
}

async fn load(
    context: BusRpcContext,
    selected: Option<String>,
    selected_entry: Option<(EntryKind, String)>,
    entries: Vec<LibraryEntry>,
) -> Result<
    (
        Vec<String>,
        Option<String>,
        Vec<(EntryKind, String, String)>,
        Vec<(String, EntryKind, String)>,
    ),
    TeamError,
> {
    let providers: Providers = from_value(dispatch(context.clone(), "listProviders", json!({})).await?)?;
    let providers: Vec<String> = providers
        .providers
        .into_iter()
        .map(|p| p.provider_name)
        .collect();
    let claims: Claims = from_value(dispatch(context.clone(), "listProviderInstalledAssets", json!({})).await?)?;
    let installations: Vec<_> = claims
        .agents
        .into_iter()
        .map(|claim| (EntryKind::Agent, claim))
        .chain(
            claims
                .skills
                .into_iter()
                .map(|claim| (EntryKind::Skill, claim)),
        )
        .filter(|(_, claim)| claim.provider_installed && claim.definition_present)
        .map(|(kind, claim)| (claim.provider_name, kind, claim.asset_id))
        .collect();
    let provider = selected
        .filter(|name| providers.contains(name))
        .or_else(|| {
            selected_entry.as_ref().and_then(|(kind, id)| {
                providers
                    .iter()
                    .find(|name| {
                        installations
                            .iter()
                            .any(|(provider, k, asset)| provider == *name && k == kind && asset == id)
                    })
                    .cloned()
            })
        })
        .or_else(|| providers.first().cloned());
    let mut results = Vec::new();
    if let Some(provider) = &provider {
        for entry in entries {
            let kind = match entry.kind {
                EntryKind::Agent => "agent",
                EntryKind::Skill => "skill",
            };
            let output: Instructions = from_value(
                dispatch(
                    context.clone(),
                    "getInstalledAssetInstructions",
                    json!({"providerName": provider, "assetKind": kind, "assetId": entry.id}),
                )
                .await?,
            )?;
            results.push((entry.kind, entry.id, output.instructions));
        }
    }
    Ok((providers, provider, results, installations))
}

impl WorkshopPage {
    pub(super) fn refresh_builtin_providers(&mut self, cx: &mut Context<Self>) {
        if self.team.builtin.saving {
            return;
        }
        self.team.builtin.generation = self.team.builtin.generation.wrapping_add(1);
        let generation = self.team.builtin.generation;
        self.team.builtin.loading = true;
        self.team.builtin.failed = false;
        self.team.builtin.error = None;
        self.team.builtin.entries.clear();
        for entry in self.team.agents.iter_mut().chain(&mut self.team.skills) {
            entry.customized = false;
        }
        let Some(domains) = self.data.domains.clone() else {
            self.team.builtin.loading = false;
            self.team.builtin.failed = true;
            return;
        };
        let entries = self
            .team
            .agents
            .iter()
            .chain(&self.team.skills)
            .filter(|entry| entry.origin == EntryOrigin::BuiltIn)
            .cloned()
            .collect();
        let provider = self.team.builtin.provider.clone();
        let selected_entry = self
            .team
            .selected
            .as_ref()
            .map(|entry| (entry.kind, entry.id.clone()));
        let task = domains
            .runtime
            .spawn(load(domains.requests, provider, selected_entry, entries));
        cx.spawn(async move |weak, cx| {
            let result = task
                .await
                .map_err(TeamError::from)
                .and_then(|result| result);
            let window = weak
                .update(cx, |page, cx| {
                    if page.team.builtin.generation != generation {
                        return None;
                    }
                    page.team.builtin.loading = false;
                    match result {
                        Ok((providers, provider, entries, installations)) => {
                            for entry in page.team.agents.iter_mut().chain(&mut page.team.skills) {
                                entry.customized = entries
                                    .iter()
                                    .any(|(kind, id, text)| *kind == entry.kind && *id == entry.id && !text.is_empty());
                            }
                            page.team.builtin.providers = providers;
                            page.team.builtin.provider = provider;
                            page.team.builtin.entries = entries;
                            page.team.builtin.installations = installations;
                        }
                        Err(error) => {
                            page.team.builtin.failed = true;
                            page.team.builtin.error = Some(error);
                        }
                    }
                    cx.notify();
                    page.team.builtin.window
                })
                .ok()
                .flatten();
            if let Some(window) = window {
                let _ = cx.update_window(window, |_, window, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        if page.team.builtin.generation == generation && !page.team.builtin.failed {
                            page.select_builtin(window, cx);
                            cx.notify();
                        }
                    });
                });
            }
        })
        .detach();
    }

    pub(super) fn select_builtin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.team.builtin.window = Some(window.window_handle());
        let selected = self
            .team
            .selected
            .as_ref()
            .map(|entry| (entry.kind, entry.id.clone()));
        if !self.team.builtin.loading && self.team.builtin.selected_entry != selected {
            self.team.builtin.selected_entry = selected.clone();
            if let Some((kind, id)) = selected {
                let provider = self
                    .team
                    .builtin
                    .providers
                    .iter()
                    .find(|provider| {
                        self.team
                            .builtin
                            .installations
                            .iter()
                            .any(|(name, k, asset)| name == *provider && *k == kind && *asset == id)
                    })
                    .cloned()
                    .or_else(|| self.team.builtin.providers.first().cloned());
                if provider != self.team.builtin.provider {
                    self.team.builtin.provider = provider;
                    self.refresh_builtin_providers(cx);
                }
            }
        }
        let text = self
            .team
            .selected
            .as_ref()
            .and_then(|selected| {
                self.team
                    .builtin
                    .entries
                    .iter()
                    .find(|(kind, id, _)| *kind == selected.kind && *id == selected.id)
            })
            .map(|(_, _, text)| text.clone())
            .unwrap_or_default();
        self.team.builtin.input = Some(cx.new(|cx| {
            let mut input = EditorState::new(window, cx);
            input.set_value(text, window, cx);
            input
        }));
    }

    fn save_builtin(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.team.selected.clone() else {
            return;
        };
        let Some(provider) = self.team.builtin.provider.clone() else {
            return;
        };
        let Some(input) = self.team.builtin.input.as_ref() else {
            return;
        };
        if self.team.builtin.loading
            || self.team.builtin.saving
            || self.team.builtin.failed
            || !self
                .team
                .builtin
                .entries
                .iter()
                .any(|(kind, id, _)| *kind == selected.kind && *id == selected.id)
        {
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            self.team.builtin.failed = true;
            cx.notify();
            return;
        };
        let instructions = input.read(cx).value().to_string();
        let kind = match selected.kind {
            EntryKind::Agent => "agent",
            EntryKind::Skill => "skill",
        };
        self.team.builtin.generation = self.team.builtin.generation.wrapping_add(1);
        let generation = self.team.builtin.generation;
        self.team.builtin.saving = true;
        self.team.builtin.write_failed = false;
        self.team.builtin.error = None;
        let task = domains.runtime.spawn(async move {
            dispatch(domains.requests, "setInstalledAssetInstructions", json!({"providerName": provider, "assetKind": kind, "assetId": selected.id, "instructions": instructions})).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task
                .await
                .map_err(TeamError::from)
                .and_then(|result| result);
            let _ = weak.update(cx, |page, cx| {
                if page.team.builtin.generation != generation {
                    return;
                }
                page.team.builtin.saving = false;
                match result {
                    Ok(_) => page.refresh_builtin_providers(cx),
                    Err(error) => {
                        page.team.builtin.write_failed = true;
                        page.team.builtin.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn body(entry: &LibraryEntry) -> String {
    let catalog = agents::library();
    match entry.kind {
        EntryKind::Agent => catalog
            .agents_for()
            .find(|item| item.id.as_ref() == entry.id)
            .map(|item| item.body.to_owned()),
        EntryKind::Skill => catalog
            .skills_for()
            .find(|item| item.id.as_ref() == entry.id)
            .and_then(|item| {
                item.bundle
                    .iter()
                    .find(|file| file.relative_path == "SKILL.md")
            })
            .map(|file| file.contents.to_string()),
    }
    .unwrap_or_default()
}

pub(super) fn render(
    page: &WorkshopPage,
    selected: &LibraryEntry,
    cx: &mut Context<WorkshopPage>,
) -> (Div, library::DetailFooter) {
    let state = &page.team.builtin;
    let available = !state.loading
        && !state.saving
        && !state.failed
        && state
            .entries
            .iter()
            .any(|(kind, id, _)| *kind == selected.kind && *id == selected.id);
    let muted = cx.theme().muted_foreground;
    // A skill's frontmatter is read for its description, not rendered as prose.
    let source = body(selected);
    let (heading, description, shown) = match selected.kind {
        EntryKind::Agent => (labels::TEAM_SYSTEM_PROMPT, None, source),
        EntryKind::Skill => (
            labels::TEAM_SKILL_FILE,
            parse_markdown(&source)
                .ok()
                .map(|(_, description, _)| description),
            without_frontmatter(&source).to_owned(),
        ),
    };
    let prompt = library::section(
        heading,
        Some(library::muted(labels::TEAM_READ_ONLY, cx)),
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(description.map(|description| div().child(description)))
            .child(crate::components::rail::rail_code_box(
                crate::components::markdown::markdown("team-builtin-prompt", shown),
                cx,
            )),
        cx,
    );
    let mut custom = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(library::muted(labels::TEAM_SHARED_CUSTOMIZATIONS, cx));
    if state.failed {
        custom = custom.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_color(cx.theme().danger)
                        .child(labels::TEAM_BUILTIN_FAILED),
                )
                .child(
                    Button::new("team-builtin-retry")
                        .outline()
                        .small()
                        .label(labels::TEAM_RETRY)
                        .on_click(cx.listener(|page, _, _, cx| page.refresh_builtin_providers(cx))),
                ),
        );
    } else if state.write_failed {
        custom = custom.child(
            div()
                .text_color(cx.theme().danger)
                .child(labels::TEAM_BUILTIN_FAILED),
        );
    } else if !state.loading && state.provider.is_none() {
        custom = custom.child(
            div()
                .text_color(muted)
                .child(labels::TEAM_PROVIDER_UNAVAILABLE),
        );
    }
    if let Some(input) = &state.input {
        custom = custom.child(
            div()
                .h(rems(16.0))
                .flex_none()
                .child(Editor::new(input).h_full().disabled(!available)),
        );
    }
    let custom = library::section(
        labels::TEAM_CUSTOMIZATIONS,
        Some(library::muted(labels::TEAM_SESSION_NOTE, cx)),
        custom,
        cx,
    );
    let footer = library::DetailFooter::new(
        library::cancel_button("team-builtin-discard")
            .disabled(!available || state.input.is_none())
            .on_click(cx.listener(|page, _, window, cx| {
                page.select_builtin(window, cx);
                cx.notify();
            })),
        library::save_button("team-builtin-save")
            .disabled(!available || state.input.is_none())
            .on_click(cx.listener(|page, _, _, cx| page.save_builtin(cx))),
    );
    let body = div()
        .flex()
        .flex_col()
        .gap(px(28.0))
        .child(prompt)
        .child(custom);
    (body, footer)
}
