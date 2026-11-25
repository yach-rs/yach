use std::collections::{BTreeMap, BTreeSet};

use aves::bus::BusRpcContext;
use corv::{AgentThemeColor, DiscussConfigOption};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Context, Div, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, button::ButtonVariants as _,
    popover::Popover, scroll::ScrollableElement as _,
};
use serde::Deserialize;
use serde_json::{from_value, json};

use crate::workshop::{WorkshopDestination, WorkshopPage};
use hades::utils::agents;
use {crate::application::theme, crate::components::Button, crate::labels::workshop as labels};

use super::builtin::{self, BuiltinState};
use super::editor::{self, EditorState};
use super::import;
use super::responses::{self, ResponseState};
use super::{TeamError, TeamSegment, dispatch};

type MemberOverrides = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamEntry {
    leader_id: String,
    name: Option<String>,
    provider_name: Option<String>,
    member_overrides: Option<MemberOverrides>,
    theme_color: Option<AgentThemeColor>,
    definition_available: bool,
    definition_kind: TeamDefinitionKind,
    members: Option<Vec<TeamMember>>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TeamDefinitionKind {
    Builtin,
    Custom,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamMember {
    agent_id: String,
    name: String,
}

#[derive(Deserialize)]
struct TeamsCatalog {
    entries: Vec<TeamEntry>,
}

#[derive(Deserialize)]
struct ProviderConfiguration {
    config: ProviderOptions,
}

#[derive(Deserialize)]
struct ProviderOptions {
    options: Vec<DiscussConfigOption>,
}

#[derive(Default)]
struct TeamDraft {
    leader: Option<String>,
    followers: BTreeSet<String>,
    skills: BTreeSet<String>,
}

#[derive(Default)]
struct TeamsState {
    entries: Vec<TeamEntry>,
    selected: Option<String>,
    draft: Option<TeamDraft>,
    model_options: BTreeMap<String, Option<DiscussConfigOption>>,
    busy: bool,
    menu: Option<String>,
    error: Option<&'static str>,
}

impl TeamsState {
    fn visible_teams(&self) -> impl Iterator<Item = &TeamEntry> {
        self.entries
            .iter()
            .filter(|team| team.definition_kind != TeamDefinitionKind::Builtin)
    }
}

fn team_picker(
    id: String,
    label: String,
    choices: Vec<(String, String, bool)>,
    active_menu: Option<&str>,
    cx: &mut Context<WorkshopPage>,
    pick: impl Fn(&mut WorkshopPage, String, &mut Context<WorkshopPage>) + Clone + 'static,
) -> Popover {
    let open = active_menu == Some(id.as_str());
    let target = cx.weak_entity();
    let open_target = target.clone();
    let menu = id.clone();
    Popover::new(SharedString::from(id))
        .anchor(Anchor::TopRight)
        .open(open)
        .on_open_change(move |open, _, cx| {
            let _ = open_target.update(cx, |page, cx| {
                if *open {
                    page.team.teams.menu = Some(menu.clone());
                } else if page.team.teams.menu.as_ref() == Some(&menu) {
                    page.team.teams.menu = None;
                }
                cx.notify();
            });
        })
        .trigger(
            Button::new("team-picker")
                .label(label)
                .outline()
                .disabled(choices.is_empty()),
        )
        .overlay_closable(true)
        .content(move |_, _, _| {
            let mut menu = div().flex().flex_col();
            for (index, (value, label, selected)) in choices.iter().enumerate() {
                let (value, target, pick) = (value.clone(), target.clone(), pick.clone());
                menu = menu.child(
                    Button::new(("team-picker-option", index))
                        .w_full()
                        .ghost()
                        .selected(*selected)
                        .child(div().w_full().text_left().child(label.clone()))
                        .on_click(move |_, _, cx| {
                            let _ = target.update(cx, |page, cx| {
                                page.team.teams.menu = None;
                                pick(page, value.clone(), cx);
                                cx.notify();
                            });
                        }),
                );
            }
            div()
                .id("team-picker-options")
                .max_h(rems(20.0))
                .w(rems(21.0))
                .child(menu)
                .overflow_y_scrollbar()
                .into_any_element()
        })
}

fn render_teams(header: Div, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let state = &page.team.teams;
    let header = header.child(
        Button::new("team-create")
            .label(labels::TEAM_NEW_GROUP)
            .outline()
            .disabled(state.busy)
            .on_click(cx.listener(|page, _, _, cx| {
                page.team.teams.draft = Some(TeamDraft::default());
                page.team.teams.selected = None;
                page.team.teams.error = None;
                cx.notify();
            })),
    );
    let mut rail = div().flex().flex_col();
    for (index, team) in state.visible_teams().enumerate() {
        let id = team.leader_id.clone();
        let name = team.name.as_ref().unwrap_or(&id).clone();
        let meta = team
            .provider_name
            .as_deref()
            .map(labels::team_provider)
            .unwrap_or_else(|| labels::TEAM_NOT_INSTALLED.to_owned());
        rail = rail.child(
            library_row(
                ("team-group", index),
                div().child(name).into_any_element(),
                meta,
                state.selected.as_ref() == Some(&id) && state.draft.is_none(),
                cx,
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                if !page.team.teams.busy {
                    page.team.teams.selected = Some(id.clone());
                    page.team.teams.draft = None;
                    page.refresh_teams(cx);
                }
            })),
        );
    }
    let mut detail = div().flex().flex_col().gap_2().p_3();
    if state.busy {
        detail = detail.child(labels::TEAM_LOADING);
    }
    if let Some(error) = state.error {
        detail = detail
            .child(div().text_color(cx.theme().danger).child(error))
            .child(
                Button::new("team-group-retry")
                    .label(labels::TEAM_RETRY)
                    .on_click(cx.listener(|page, _, _, cx| page.refresh_teams(cx))),
            );
    }
    if !state.busy {
        detail = detail.child(if let Some(draft) = &state.draft {
            render_team_draft(page, draft, cx)
        } else if let Some(team) = state
            .visible_teams()
            .find(|entry| Some(&entry.leader_id) == state.selected.as_ref())
        {
            render_team_group(page, team, cx)
        } else {
            div().child(labels::TEAM_SELECT)
        });
    }
    div()
        .flex()
        .flex_col()
        .h_full()
        .min_h_0()
        .gap_3()
        .child(header)
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .border_1()
                .border_color(cx.theme().border)
                .child(library_rail("team-groups-scroll".into(), rail, cx))
                .child(
                    div()
                        .id("team-group-detail")
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(detail)
                        .overflow_y_scrollbar(),
                ),
        )
}

fn render_team_group(page: &WorkshopPage, team: &TeamEntry, cx: &mut Context<WorkshopPage>) -> Div {
    let mut view = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(theme::section_heading(
            team.name.as_ref().unwrap_or(&team.leader_id).clone(),
        ));
    let provider = team.provider_name.as_deref();
    let active_menu = page.team.teams.menu.as_deref();
    let provider_label = provider
        .map(labels::team_provider)
        .unwrap_or_else(|| labels::TEAM_NOT_INSTALLED.to_owned());
    let mut installation = div()
        .flex()
        .items_center()
        .gap_2()
        .child(labels::TEAM_INSTALLATION);
    if team.definition_available {
        let providers = page
            .team
            .builtin
            .providers
            .iter()
            .filter(|name| provider != Some(name.as_str()))
            .map(|name| (name.clone(), labels::team_provider(name), false))
            .collect();
        installation = installation.child(team_picker(
            "team-installation-provider".to_owned(),
            provider_label,
            providers,
            active_menu,
            cx,
            |page, provider, cx| page.save_team_installation(provider, None, cx),
        ));
    } else {
        installation = installation.child(provider_label);
    }
    if provider.is_some() {
        let leader = team.leader_id.clone();
        installation = installation.child(
            Button::new("team-uninstall")
                .label(labels::TEAM_UNINSTALL)
                .outline()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.team_action(Some(("uninstallTeam", json!({"leaderId":leader}))), cx);
                })),
        );
    }
    view = view.child(installation);
    let option = provider
        .and_then(|provider| page.team.teams.model_options.get(provider))
        .and_then(Option::as_ref);
    for member in team.members.as_deref().unwrap_or_default() {
        let role = if member.agent_id == team.leader_id {
            labels::TEAM_LEADER
        } else {
            labels::TEAM_SUBAGENT
        };
        let mut row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div().child(member.name.clone()).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(role),
                ),
            );
        if let (Some(provider), Some(option)) = (provider, option) {
            let value = team
                .member_overrides
                .as_ref()
                .and_then(|values| values.get(&member.agent_id))
                .and_then(|settings| settings.get(&option.id));
            let label = value
                .map(|value| {
                    option
                        .options
                        .iter()
                        .find(|choice| &choice.value == value)
                        .map_or_else(|| value.clone(), |choice| choice.label.clone())
                })
                .unwrap_or_else(|| labels::TEAM_MODEL_DEFAULT.to_owned());
            let choices = std::iter::once((String::new(), labels::TEAM_MODEL_DEFAULT.to_owned(), value.is_none()))
                .chain(
                    option
                        .options
                        .iter()
                        .map(|choice| (choice.value.clone(), choice.label.clone(), value == Some(&choice.value))),
                )
                .collect();
            let (provider, member, option) = (provider.to_owned(), member.agent_id.clone(), option.id.clone());
            row = row.child(team_picker(
                ["team-model-", &member].concat(),
                label,
                choices,
                active_menu,
                cx,
                move |page, value, cx| {
                    page.save_team_installation(provider.clone(), Some((member.clone(), option.clone(), value)), cx)
                },
            ));
        }
        view = view.child(row);
    }
    if provider.is_some() && option.is_none() && team.definition_available {
        view = view.child(labels::TEAM_MODELS_UNAVAILABLE);
    }
    view
}

fn render_team_draft(page: &WorkshopPage, draft: &TeamDraft, cx: &mut Context<WorkshopPage>) -> Div {
    let active_menu = page.team.teams.menu.as_deref();
    let leader = page
        .team
        .agents
        .iter()
        .find(|agent| Some(&agent.id) == draft.leader.as_ref());
    let agents = page.team.agents.iter();
    let leaders = agents
        .clone()
        .filter(|agent| {
            !page
                .team
                .teams
                .entries
                .iter()
                .any(|team| team.leader_id == agent.id)
        })
        .map(|agent| {
            (
                agent.id.clone(),
                agent.name.clone(),
                Some(&agent.id) == draft.leader.as_ref(),
            )
        })
        .collect();
    let followers = agents
        .filter(|agent| Some(&agent.id) != draft.leader.as_ref())
        .map(|agent| {
            (
                agent.id.clone(),
                agent.name.clone(),
                draft.followers.contains(&agent.id),
            )
        })
        .collect();
    let skills = page
        .team
        .skills
        .iter()
        .map(|skill| (skill.id.clone(), skill.name.clone(), draft.skills.contains(&skill.id)))
        .collect();
    div().flex().flex_col().gap_3().child(theme::section_heading(labels::TEAM_NEW_GROUP))
        .child(div().flex().gap_2().child(labels::TEAM_LEADER).child(team_picker("team-draft-leader".to_owned(),
            leader.map_or_else(|| labels::TEAM_CHOOSE_LEADER.to_owned(), |agent| agent.name.clone()), leaders, active_menu, cx,
            |page, id, _| if let Some(draft) = &mut page.team.teams.draft {
                draft.followers.remove(&id);
                draft.leader = Some(id);
            })))
        .child(div().flex().gap_2().child(team_picker("team-draft-followers".to_owned(),
            labels::team_count(labels::TEAM_SUBAGENTS, draft.followers.len()), followers, active_menu, cx,
            |page, id, _| if let Some(draft) = &mut page.team.teams.draft && !draft.followers.remove(&id) { draft.followers.insert(id); }
            )).child(team_picker("team-draft-skills".to_owned(),
            labels::team_count(labels::TEAM_SKILLS, draft.skills.len()), skills, active_menu, cx,
            |page, id, _| if let Some(draft) = &mut page.team.teams.draft && !draft.skills.remove(&id) { draft.skills.insert(id);
            })))
        .child(div().flex().gap_2()
            .child(Button::new("team-draft-cancel").label(labels::TEAM_CANCEL).outline()
                .on_click(cx.listener(|page, _, _, cx| { page.team.teams.draft = None; cx.notify(); })))
            .child(Button::new("team-draft-save").label(labels::TEAM_CREATE_GROUP).primary().disabled(leader.is_none())
                .on_click(cx.listener(|page, _, _, cx| {
                    let Some(draft) = &page.team.teams.draft else { return; };
                    let Some(leader) = page.team.agents.iter().find(|agent| Some(&agent.id) == draft.leader.as_ref()) else { return; };
                    let input = json!({"leaderId":leader.id,"displayName":leader.name,"followers":draft.followers,"skills":draft.skills});
                    page.team.teams.selected = Some(leader.id.clone());
                    page.team_action(Some(("createCustomTeam", input)), cx);
                }))))
}

async fn team_models(context: BusRpcContext, provider: &str) -> Result<Option<DiscussConfigOption>, TeamError> {
    let output: ProviderConfiguration =
        from_value(dispatch(context, "getProviderConfig", json!({"providerName": provider})).await?)?;
    Ok(output
        .config
        .options
        .into_iter()
        .find(|option| option.category == "model"))
}

impl WorkshopPage {
    fn refresh_teams(&mut self, cx: &mut Context<Self>) {
        self.team_action(None, cx);
    }

    fn team_action(&mut self, operation: Option<(&'static str, serde_json::Value)>, cx: &mut Context<Self>) {
        if self.team.teams.busy {
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            self.team.teams.error = Some(labels::TEAM_LOAD_FAILED);
            cx.notify();
            return;
        };
        self.team.teams.busy = true;
        self.team.teams.error = None;
        let selected = self.team.teams.selected.clone();
        let task = domains.runtime.spawn(async move {
            let requests = domains.requests;
            let warning = if let Some((name, input)) = operation {
                let reply = dispatch(requests.clone(), name, input).await?;
                reply
                    .get("warnings")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|rows| !rows.is_empty())
            } else {
                false
            };
            let catalog: TeamsCatalog = from_value(dispatch(requests.clone(), "listTeamCatalog", json!({})).await?)?;
            let models = if let Some(provider) = catalog
                .entries
                .iter()
                .find(|entry| Some(&entry.leader_id) == selected.as_ref())
                .and_then(|entry| entry.provider_name.clone())
            {
                let result = team_models(requests, &provider).await;
                Some((provider, result))
            } else {
                None
            };
            Ok::<_, TeamError>((catalog, models, warning))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                let state = &mut page.team.teams;
                state.busy = false;
                match result {
                    Ok(Ok((catalog, models, warning))) => {
                        state.entries = catalog.entries;
                        if warning {
                            state.error = Some(labels::TEAM_INSTALL_WARNINGS);
                        }
                        if let Some((provider, result)) = models {
                            match result {
                                Ok(option) => {
                                    state.model_options.insert(provider, option);
                                }
                                Err(error) => {
                                    state.model_options.remove(&provider);
                                    state.error = Some(labels::TEAM_MODELS_UNAVAILABLE);
                                    tracing::warn!(%error, "Could not load Workshop team model options");
                                }
                            }
                        }
                        if state.draft.as_ref().and_then(|draft| draft.leader.as_ref()) == state.selected.as_ref()
                            && state
                                .entries
                                .iter()
                                .any(|entry| Some(&entry.leader_id) == state.selected.as_ref())
                        {
                            state.draft = None;
                        }
                    }
                    Ok(Err(error)) => {
                        state.error = Some(labels::TEAM_CHANGE_FAILED);
                        tracing::warn!(%error, "Workshop team operation failed");
                    }
                    Err(error) => {
                        state.error = Some(labels::TEAM_CHANGE_FAILED);
                        tracing::warn!(%error, "Workshop team task failed");
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_team_installation(
        &mut self,
        provider: String,
        model: Option<(String, String, String)>,
        cx: &mut Context<Self>,
    ) {
        let state = &self.team.teams;
        let Some(team) = state
            .entries
            .iter()
            .find(|team| Some(&team.leader_id) == state.selected.as_ref())
        else {
            return;
        };
        let mut overrides = if team.provider_name.as_ref() == Some(&provider) {
            team.member_overrides.clone().unwrap_or_default()
        } else {
            MemberOverrides::new()
        };
        if let Some((member, option, value)) = model {
            let settings = overrides.entry(member).or_default();
            if value.is_empty() {
                settings.remove(&option);
            } else {
                settings.insert(option, value);
            }
            overrides.retain(|_, values| !values.is_empty());
        }
        let operation = if team.provider_name.is_some() {
            "editTeam"
        } else {
            "installTeam"
        };
        let input = json!({"leaderId":team.leader_id,"providerName":provider,"memberOverrides":overrides,"themeColor":team.theme_color});
        self.team_action(Some((operation, input)), cx);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EntryKind {
    Agent,
    Skill,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EntryOrigin {
    BuiltIn,
    Custom,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LibraryEntry {
    pub(super) kind: EntryKind,
    pub(super) origin: EntryOrigin,
    pub(super) id: String,
    pub(super) name: String,
    pub(super) job_title: Option<String>,
    pub(super) customized: bool,
}

#[derive(Clone, Copy)]
pub(super) enum PendingDialog {
    Import,
    New,
}

pub(in crate::workshop) struct TeamState {
    teams: TeamsState,
    pub(super) agents: Vec<LibraryEntry>,
    pub(super) skills: Vec<LibraryEntry>,
    pub(super) responses: ResponseState,
    pub(super) selected: Option<LibraryEntry>,
    pub(super) pending_dialog: Option<PendingDialog>,
    pub(super) builtin: BuiltinState,
    pub(super) editor: EditorState,
    generation: u64,
    pub(super) loading: bool,
    pub(super) failed: bool,
    error: Option<TeamError>,
}

impl Default for TeamState {
    fn default() -> Self {
        let catalog = agents::library();
        let agents = catalog
            .agents_for()
            .map(|entry| LibraryEntry {
                kind: EntryKind::Agent,
                origin: EntryOrigin::BuiltIn,
                id: entry.id.as_ref().to_owned(),
                name: entry.name.to_owned(),
                job_title: Some(entry.job_title.to_owned()),
                customized: false,
            })
            .collect();
        let skills = catalog
            .skills_for()
            .map(|entry| LibraryEntry {
                kind: EntryKind::Skill,
                origin: EntryOrigin::BuiltIn,
                id: entry.id.as_ref().to_owned(),
                name: entry.name.to_owned(),
                job_title: None,
                customized: false,
            })
            .collect();
        Self {
            teams: TeamsState::default(),
            agents,
            skills,
            responses: ResponseState::default(),
            selected: None,
            pending_dialog: None,
            builtin: BuiltinState::default(),
            editor: EditorState::default(),
            generation: 0,
            loading: false,
            failed: false,
            error: None,
        }
    }
}

#[derive(Deserialize)]
struct CustomEntry {
    id: String,
    name: String,
    #[serde(rename = "jobTitle")]
    job_title: Option<String>,
}

#[derive(Deserialize)]
struct CustomEntries {
    entries: Vec<CustomEntry>,
}

fn custom_entries(entries: Vec<CustomEntry>, kind: EntryKind) -> Vec<LibraryEntry> {
    entries
        .into_iter()
        .map(|entry| LibraryEntry {
            kind,
            origin: EntryOrigin::Custom,
            id: entry.id,
            name: entry.name,
            job_title: entry.job_title,
            customized: false,
        })
        .collect()
}

async fn read_custom(context: BusRpcContext) -> Result<(Vec<LibraryEntry>, Vec<LibraryEntry>), TeamError> {
    let (agents, skills) = tokio::join!(
        dispatch(context.clone(), "listCustomAgents", json!({})),
        dispatch(context, "listCustomSkills", json!({})),
    );
    let agents: CustomEntries = from_value(agents?)?;
    let skills: CustomEntries = from_value(skills?)?;
    Ok((
        custom_entries(agents.entries, EntryKind::Agent),
        custom_entries(skills.entries, EntryKind::Skill),
    ))
}

impl WorkshopPage {
    pub(in crate::workshop) fn refresh_team(&mut self, cx: &mut Context<Self>) {
        self.refresh_teams(cx);
        self.refresh_team_responses(cx);
        self.refresh_builtin_providers(cx);
        self.team.generation = self.team.generation.wrapping_add(1);
        let generation = self.team.generation;
        let Some(domains) = self.data.domains.clone() else {
            self.team.failed = true;
            self.team.loading = false;
            cx.notify();
            return;
        };
        self.team.loading = true;
        self.team.failed = false;
        self.team.error = None;
        let task = domains.runtime.spawn(read_custom(domains.requests));
        cx.spawn(async move |weak, cx| {
            let result = task
                .await
                .map_err(TeamError::from)
                .and_then(|result| result);
            let _ = weak.update(cx, |page, cx| {
                if page.team.generation != generation {
                    return;
                }
                page.team.loading = false;
                match result {
                    Ok((agents, skills)) => {
                        page.team
                            .agents
                            .retain(|entry| entry.origin == EntryOrigin::BuiltIn);
                        page.team
                            .skills
                            .retain(|entry| entry.origin == EntryOrigin::BuiltIn);
                        page.team.agents.extend(agents);
                        page.team.skills.extend(skills);
                        if let Some(selected) = page.team.selected.as_ref() {
                            let refreshed = page
                                .team
                                .agents
                                .iter()
                                .chain(&page.team.skills)
                                .find(|entry| {
                                    entry.kind == selected.kind
                                        && entry.origin == selected.origin
                                        && entry.id == selected.id
                                })
                                .cloned();
                            if let Some(refreshed) = refreshed {
                                page.team.selected = Some(refreshed);
                            }
                        }
                        page.team.failed = false;
                    }
                    Err(error) => {
                        page.team.failed = true;
                        page.team.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

pub(in crate::workshop) fn library_row(
    id: impl Into<ElementId>,
    name: AnyElement,
    meta: impl Into<SharedString>,
    chosen: bool,
    cx: &App,
) -> Stateful<Div> {
    library_row_with_roles(id, name, meta, chosen, None, cx)
}

fn library_row_with_roles(
    id: impl Into<ElementId>,
    name: AnyElement,
    meta: impl Into<SharedString>,
    chosen: bool,
    roles: Option<Div>,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .when(chosen, |row| row.bg(cx.theme().list_active))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(name)
                .child(
                    div()
                        .when(roles.is_some(), |meta| meta.truncate())
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(meta.into()),
                ),
        )
        .children(roles)
}

fn team_role_pill(leader: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (label, color) = if leader {
        (labels::TEAM_LEADER, theme.primary)
    } else {
        (labels::TEAM_ROLE_FOLLOWER, theme.magenta)
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .rounded_full()
        .bg(theme.secondary)
        .text_color(theme.foreground)
        .text_xs()
        .child(div().size(rems(0.3)).flex_none().rounded_full().bg(color))
        .child(label)
}

pub(in crate::workshop) fn library_rail(id: ElementId, contents: Div, cx: &App) -> impl gpui::IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .w(rems(19.0))
        .flex_shrink_0()
        .min_w_0()
        .min_h_0()
        .border_r_1()
        .border_color(cx.theme().border)
        .child(contents)
        .id(id)
        .overflow_y_scrollbar()
}

impl TeamState {
    pub(in crate::workshop) fn library_row(
        id: impl Into<ElementId>,
        name: AnyElement,
        meta: impl Into<SharedString>,
        chosen: bool,
        cx: &App,
    ) -> Stateful<Div> {
        library_row(id, name, meta, chosen, cx)
    }

    pub(in crate::workshop) fn library_rail(id: ElementId, contents: Div, cx: &App) -> impl gpui::IntoElement + use<> {
        library_rail(id, contents, cx)
    }
}

pub(super) fn render(segment: TeamSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let mut tabs = div().flex().items_center();
    for (id, label, count, choice) in [
        (
            "team-teams",
            labels::TEAM_TEAMS,
            page.team.teams.visible_teams().count(),
            TeamSegment::Teams,
        ),
        (
            "team-agents",
            labels::TEAM_AGENTS,
            page.team.agents.len(),
            TeamSegment::Agents,
        ),
        (
            "team-skills",
            labels::TEAM_SKILLS,
            page.team.skills.len(),
            TeamSegment::Skills,
        ),
        (
            "team-responses",
            labels::TEAM_RESPONSES,
            page.team.responses.entries.len(),
            TeamSegment::Responses,
        ),
    ] {
        let button = Button::new(id)
            .label(labels::team_count(label, count))
            .outline();
        let button = if segment == choice { button.primary() } else { button };
        tabs = tabs.child(button.on_click(cx.listener(move |page, _, _, cx| {
            page.team.selected = None;
            page.select(WorkshopDestination::Team(choice), cx);
        })));
    }
    let mut header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(tabs)
        .child(div().flex_1());
    if segment == TeamSegment::Teams {
        return render_teams(header, page, cx);
    }
    if segment == TeamSegment::Responses {
        header = header.child(
            Button::new("team-response-new")
                .label(labels::TEAM_RESPONSE_NEW)
                .outline()
                .on_click(cx.listener(|page, _, window, cx| page.new_team_response(window, cx))),
        );
        return div()
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .gap_3()
            .child(header)
            .child(responses::render(page, cx));
    }
    header = header
        .child(
            Button::new("team-import")
                .label(labels::TEAM_IMPORT)
                .outline()
                .on_click(cx.listener(|page, _, window, cx| {
                    page.team.pending_dialog = Some(PendingDialog::Import);
                    import::open(page, window, cx);
                })),
        )
        .child(
            Button::new("team-new")
                .label(labels::TEAM_NEW)
                .outline()
                .on_click(cx.listener(|page, _, window, cx| {
                    page.team.pending_dialog = Some(PendingDialog::New);
                    import::open(page, window, cx);
                })),
        );
    let entries: &[LibraryEntry] = match segment {
        TeamSegment::Agents => &page.team.agents,
        TeamSegment::Skills => &page.team.skills,
        TeamSegment::Teams | TeamSegment::Responses => &[],
    };
    let mut entries: Vec<_> = entries
        .iter()
        .map(|entry| {
            let teams = &page.team.teams.entries;
            let leader = entry.kind == EntryKind::Agent && teams.iter().any(|team| team.leader_id == entry.id);
            let follower = entry.kind == EntryKind::Agent
                && teams
                    .iter()
                    .filter(|team| team.leader_id != entry.id)
                    .filter_map(|team| team.members.as_ref())
                    .flatten()
                    .any(|member| member.agent_id == entry.id);
            (entry, leader, follower)
        })
        .collect();
    if segment == TeamSegment::Agents {
        entries.sort_by_cached_key(|(entry, leader, member)| match (entry.origin, *leader, *member) {
            (EntryOrigin::BuiltIn, _, _) => (0, String::new()),
            (EntryOrigin::Custom, true, _) => (1, entry.name.to_lowercase()),
            (EntryOrigin::Custom, false, true) => (2, entry.name.to_lowercase()),
            (EntryOrigin::Custom, false, false) => (3, entry.name.to_lowercase()),
        });
    }
    let mut rail = div().flex().flex_col();
    for (index, (entry, leader, member)) in entries.iter().copied().enumerate() {
        let chosen = page.team.selected.as_ref().is_some_and(|selected| {
            selected.kind == entry.kind && selected.origin == entry.origin && selected.id == entry.id
        });
        let selected = entry.clone();
        let name = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().min_w_0().truncate().child(entry.name.clone()))
            .when(entry.customized, |name| {
                name.child(Icon::default().data(PENCIL).small()).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::TEAM_CUSTOMIZED),
                )
            })
            .into_any_element();
        let meta = labels::team_entry_meta(
            match entry.origin {
                EntryOrigin::BuiltIn => labels::TEAM_BUILT_IN,
                EntryOrigin::Custom => labels::TEAM_CUSTOM,
            },
            entry
                .job_title
                .as_deref()
                .filter(|title| !title.trim().is_empty()),
        );
        let roles = (leader || member).then(|| {
            div()
                .flex()
                .flex_col()
                .items_end()
                .flex_none()
                .gap_1()
                .when(leader, |roles| roles.child(team_role_pill(true, cx)))
                .when(member, |roles| roles.child(team_role_pill(false, cx)))
        });
        let row = library_row_with_roles(("team-entry", index), name, meta, chosen, roles, cx).on_click(cx.listener(
            move |page, _, window, cx| {
                page.team.selected = Some(selected.clone());
                if selected.origin == EntryOrigin::BuiltIn {
                    page.select_builtin(window, cx);
                } else {
                    page.select_custom(window, cx);
                }
                cx.notify();
            },
        ));
        rail = rail.child(row);
    }
    if entries.is_empty() {
        rail = rail
            .child(div().px_3().py_2().child(labels::TEAM_EMPTY))
            .child(
                Button::new("team-empty-new")
                    .label(labels::TEAM_NEW)
                    .ghost()
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.team.pending_dialog = Some(PendingDialog::New);
                        import::open(page, window, cx);
                    })),
            );
    }
    let mut editor = div().flex().flex_col().flex_1().min_w_0().min_h_0().p_3();
    if let Some(selected) = &page.team.selected {
        editor = if selected.origin == EntryOrigin::BuiltIn {
            editor.child(builtin::render(page, selected, cx))
        } else {
            editor.child(editor::render(page, selected, cx))
        };
    } else {
        editor = editor.child(labels::TEAM_SELECT);
    }
    let mut view = div()
        .flex()
        .flex_col()
        .h_full()
        .min_h_0()
        .gap_3()
        .child(header);
    if page.team.loading {
        view = view.child(labels::TEAM_LOADING);
    }
    if page.team.failed {
        view = view.child(labels::TEAM_LOAD_FAILED).child(
            Button::new("team-retry")
                .label(labels::TEAM_RETRY)
                .on_click(cx.listener(|page, _, _, cx| page.refresh_team(cx))),
        );
    }
    view.child(
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .border_1()
            .border_color(cx.theme().border)
            .child(library_rail("team-library-scroll".into(), rail, cx))
            .child(editor),
    )
}

// Phosphor Icons "pencil" (regular), Copyright (c) 2023 Phosphor Icons, MIT License.
const PENCIL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M227.3,73.4,182.6,28.7a16,16,0,0,0-22.6,0L36.7,152A15.9,15.9,0,0,0,32,163.3V208a16,16,0,0,0,16,16H92.7a15.9,15.9,0,0,0,11.3-4.7L227.3,96a16,16,0,0,0,0-22.6ZM92.7,208H48V163.3L136,75.3,180.7,120ZM192,108.7,147.3,64l24-24L216,84.7Z"/></svg>"#;
