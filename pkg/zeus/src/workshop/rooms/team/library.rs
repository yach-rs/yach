use std::collections::{BTreeMap, BTreeSet};

use aves::bus::BusRpcContext;
use corv::{AgentThemeColor, DiscussConfigOption};
use gpui::{
    Anchor, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Subscription, Window, div, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, FocusableExt as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    popover::Popover,
    scroll::ScrollableElement as _,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};
use serde::Deserialize;
use serde_json::{from_value, json};

use crate::components::Input;
use crate::workshop::WorkshopPage;
use hades::documents::estimate_tokens;
use hades::utils::{acp_registry, agents};
use hermes::GlobalUnit;
use {crate::components::Button, crate::components::library, crate::labels::workshop as labels};

use super::builtin::{self, BuiltinState};
use super::editor::{self, EditorState};
use super::import;
use super::responses::{self, ResponseState};
use super::{TeamAssignments, TeamError, TeamSegment, dispatch};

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
    skill_ids: Option<Vec<String>>,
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

/// Installation and model picks for one team, held until Save.
struct TeamPending {
    leader: String,
    provider: String,
    overrides: MemberOverrides,
}

#[derive(Default)]
struct TeamsState {
    pending: Option<TeamPending>,
    entries: Vec<TeamEntry>,
    selected: Option<String>,
    draft: Option<TeamDraft>,
    model_options: BTreeMap<String, Option<DiscussConfigOption>>,
    model_selects: BTreeMap<String, TeamModelSelect>,
    busy: bool,
    menu: Option<String>,
    error: Option<&'static str>,
    assignments: Option<TeamAssignmentView>,
}

struct TeamAssignmentView {
    key: (String, String),
    entity: Entity<TeamAssignments>,
    _watch: Subscription,
}

#[derive(Debug, PartialEq, Eq)]
enum TeamSection {
    Agents,
    Permissions,
    Skills,
}

const TEAM_SECTION_ORDER: [TeamSection; 3] = [TeamSection::Agents, TeamSection::Permissions, TeamSection::Skills];

impl TeamsState {
    fn write_failed(&mut self) {
        self.error = Some(labels::TEAM_CHANGE_FAILED);
    }
}

#[cfg(test)]
mod team_detail_tests {
    use super::{TEAM_SECTION_ORDER, TeamSection, TeamsState};
    use crate::labels::workshop as labels;

    #[test]
    fn detail_orders_agents_permissions_then_skills() {
        assert_eq!(
            TEAM_SECTION_ORDER,
            [TeamSection::Agents, TeamSection::Permissions, TeamSection::Skills]
        );
    }

    #[test]
    fn failed_team_write_uses_existing_visible_error() {
        let mut state = TeamsState::default();
        state.write_failed();
        assert_eq!(state.error, Some(labels::TEAM_CHANGE_FAILED));
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ModelChoice {
    value: String,
    label: SharedString,
}

impl SelectItem for ModelChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }
    fn value(&self) -> &String {
        &self.value
    }
}

struct TeamModelSelect {
    key: (String, String, String, String),
    choices: Vec<ModelChoice>,
    state: Entity<SelectState<SearchableVec<ModelChoice>>>,
    _events: Subscription,
}

impl WorkshopPage {
    pub(in crate::workshop) fn sync_team_model_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.team.teams;
        let Some((team, provider, option)) = state
            .entries
            .iter()
            .find(|team| Some(&team.leader_id) == state.selected.as_ref())
            .and_then(|team| {
                let provider = team.provider_name.as_ref()?;
                Some((team, provider, state.model_options.get(provider)?.as_ref()?))
            })
        else {
            state.model_selects.clear();
            return;
        };
        let choices = std::iter::once(ModelChoice {
            value: String::new(),
            label: labels::TEAM_MODEL_DEFAULT.into(),
        })
        .chain(option.options.iter().map(|choice| ModelChoice {
            value: choice.value.clone(),
            label: choice.label.clone().into(),
        }))
        .collect::<Vec<_>>();
        let members = team.members.as_deref().unwrap_or_default();
        state
            .model_selects
            .retain(|id, _| members.iter().any(|member| &member.agent_id == id));
        for member in members {
            let current = team
                .member_overrides
                .as_ref()
                .and_then(|overrides| overrides.get(&member.agent_id))
                .and_then(|settings| settings.get(&option.id))
                .cloned()
                .unwrap_or_default();
            let key = (
                team.leader_id.clone(),
                provider.clone(),
                option.id.clone(),
                current.clone(),
            );
            if state
                .model_selects
                .get(&member.agent_id)
                .is_some_and(|select| select.key == key && select.choices == choices)
            {
                continue;
            }
            let select =
                cx.new(|cx| SelectState::new(SearchableVec::new(choices.clone()), None, window, cx).searchable(true));
            select.update(cx, |select, cx| select.set_selected_value(&current, window, cx));
            let (provider, member_id, option_id) = (provider.clone(), member.agent_id.clone(), option.id.clone());
            let events = cx.subscribe(
                &select,
                move |page, _, event: &SelectEvent<SearchableVec<ModelChoice>>, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event
                        && value != &current
                    {
                        page.stage_team_installation(
                            provider.clone(),
                            Some((member_id.clone(), option_id.clone(), value.clone())),
                            cx,
                        );
                    }
                },
            );
            state.model_selects.insert(
                member.agent_id.clone(),
                TeamModelSelect {
                    key,
                    choices: choices.clone(),
                    state: select,
                    _events: events,
                },
            );
        }
    }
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

fn render_teams(page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let Some(search) = page.library_search() else {
        return div();
    };
    let query = search.read(cx).value().trim().to_lowercase();
    let state = &page.team.teams;
    let create = library::new_button("team-create", labels::TEAM_NEW_GROUP)
        .disabled(state.busy)
        .on_click(cx.listener(|page, _, _, cx| {
            page.team.teams.draft = Some(TeamDraft::default());
            page.team.teams.selected = None;
            page.team.teams.assignments = None;
            page.team.teams.error = None;
            cx.notify();
        }));
    let mut rail = div().flex().flex_col();
    let mut cards = page.library_cards();
    cards.drafting(state.draft.is_some());
    let mut matches = 0;
    for team in state.visible_teams() {
        let id = team.leader_id.clone();
        let name = team.name.as_ref().unwrap_or(&id).clone();
        let meta = team_contents(team);
        if !name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query) {
            cards.hidden(id);
            continue;
        }
        matches += 1;
        let (mark, meta, badge) = team_face(team, cx);
        let row = library::undated_catalog_card(
            gpui::ElementId::Name(id.clone().into()),
            name.clone(),
            meta,
            state.selected.as_ref() == Some(&id) && state.draft.is_none(),
            badge,
            mark,
            cx,
        );
        let open = cx.listener(move |page, _, _, cx| {
            if !page.team.teams.busy {
                page.team.teams.selected = Some(id.clone());
                page.team.teams.draft = None;
                page.refresh_teams(cx);
            }
        });
        // A team comes from the catalog; it is installed or uninstalled, never renamed or removed.
        let mut menu = library::CardMenu::new(library::ItemAction::NotOffered, library::ItemAction::NotOffered);
        if team.provider_name.is_some() {
            let page = cx.weak_entity();
            let leader = team.leader_id.clone();
            menu = menu.more(vec![library::MenuEntry::new(labels::TEAM_UNINSTALL, move |_, cx| {
                let _ = page.update(cx, |page, cx| {
                    page.team_action(Some(("uninstallTeam", json!({"leaderId":leader}))), cx);
                });
            })]);
        }
        cards.push(team.leader_id.clone(), name, row, open, menu);
    }
    if matches == 0 && !query.is_empty() && !state.busy {
        rail = rail.child(library::list_note(labels::LIBRARY_NO_MATCHES, cx));
    }
    let actions = state.selected.as_ref().and_then(|id| cards.actions(id));
    let rail = cards.render(rail, cx);
    let selected = state
        .visible_teams()
        .find(|entry| Some(&entry.leader_id) == state.selected.as_ref());
    let detail = match (&state.draft, selected, actions) {
        _ if state.busy => library::empty_detail(labels::TEAM_LOADING, cx),
        _ if state.error.is_some() => library::empty_detail_with(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(
                    state
                        .error
                        .map(|error| div().text_color(cx.theme().danger).child(error)),
                )
                .child(
                    Button::new("team-group-retry")
                        .outline()
                        .small()
                        .label(labels::TEAM_RETRY)
                        .on_click(cx.listener(|page, _, _, cx| page.refresh_teams(cx))),
                ),
        ),
        (Some(draft), _, _) => {
            let icon = library::CardIcon::Mark(library::TEAM_GLYPH);
            let header = library::DetailHeader::new(icon, labels::TEAM_NEW_GROUP, labels::LIBRARY_NOT_SAVED)
                .pill(library::pill(labels::LIBRARY_DRAFT, library::PillTone::Yellow, cx));
            let body = library::panel().child(render_team_draft(page, draft, cx));
            library::detail("team-group-detail", header, body, team_draft_footer(page, cx), cx)
        }
        (None, Some(team), Some(actions)) => {
            let (mark, meta, badge) = team_face(team, cx);
            let name = team.name.as_ref().unwrap_or(&team.leader_id).clone();
            let header = library::DetailHeader::new(mark, name, meta)
                .pill(badge)
                .control(team_provider_control(page, team, cx))
                .actions(actions);
            let body = library::panel().child(render_team_group(page, team, cx));
            library::detail("team-group-detail", header, body, team_group_footer(page, cx), cx)
        }
        _ => library::empty_detail(labels::TEAM_SELECT, cx),
    };
    div()
        .flex()
        .flex_col()
        .h_full()
        .min_h_0()
        .gap_3()
        .child(library::frame(
            library::sidebar_with(
                "team-groups-scroll",
                labels::TEAM_TEAMS,
                create,
                Input::new(search),
                None,
                rail,
                cx,
            ),
            detail,
            cx,
        ))
}

/// A team's subtitle: its agents and skills.
fn team_contents(team: &TeamEntry) -> String {
    labels::team_contents(
        team.members.as_ref().map_or(0, Vec::len),
        team.skill_ids.as_ref().map_or(0, Vec::len),
    )
}

/// A team's card values, shared by its card and its detail header: its provider's mark, contents line and pill.
fn team_face(team: &TeamEntry, cx: &mut Context<WorkshopPage>) -> (library::CardIcon, String, library::CardPill) {
    let mark = team
        .provider_name
        .as_deref()
        .and_then(acp_registry::icon)
        .map_or_else(|| library::CardIcon::Mark(library::TEAM_GLYPH), library::CardIcon::Logo);
    let meta = team_contents(team);
    let badge = match (team.provider_name.is_some(), team.definition_available) {
        (_, false) => library::pill(labels::CARD_UNAVAILABLE, library::PillTone::Orange, cx),
        (true, true) => library::pill(labels::CARD_INSTALLED, library::PillTone::Green, cx),
        (false, true) => library::pill(labels::CARD_NOT_INSTALLED, library::PillTone::Blue, cx),
    };
    (mark, meta, badge)
}

/// The team's provider choice, a picker in its detail header: which provider the team is installed for.
fn team_provider_control(page: &WorkshopPage, team: &TeamEntry, cx: &mut Context<WorkshopPage>) -> gpui::AnyElement {
    let provider = staged_provider(page, team).or(team.provider_name.as_deref());
    let provider_label = provider
        .map(labels::team_provider)
        .unwrap_or_else(|| labels::TEAM_NOT_INSTALLED.to_owned());
    if !team.definition_available {
        return div()
            .text_color(cx.theme().muted_foreground)
            .child(provider_label)
            .into_any_element();
    }
    let providers = page
        .team
        .builtin
        .providers
        .iter()
        .filter(|name| provider != Some(name.as_str()))
        .map(|name| (name.clone(), labels::team_provider(name), false))
        .collect();
    team_picker(
        "team-installation-provider".to_owned(),
        provider_label,
        providers,
        page.team.teams.menu.as_deref(),
        cx,
        |page, provider, cx| page.stage_team_installation(provider, None, cx),
    )
    .into_any_element()
}

/// The provider picked for this team and not yet saved.
fn staged_provider<'a>(page: &'a WorkshopPage, team: &TeamEntry) -> Option<&'a str> {
    page.team
        .teams
        .pending
        .as_ref()
        .filter(|pending| pending.leader == team.leader_id)
        .map(|pending| pending.provider.as_str())
}

/// A team's detail: agents, permissions, then skills.
fn render_team_group(page: &WorkshopPage, team: &TeamEntry, cx: &mut Context<WorkshopPage>) -> Div {
    let staged = staged_provider(page, team);
    let provider = staged.or(team.provider_name.as_deref());
    // Model choices belong to the saved provider; a newly picked one offers them after Save.
    let provider_changed = staged.is_some_and(|staged| Some(staged) != team.provider_name.as_deref());
    let mut agents = library::list_box(cx);
    for (index, member) in team
        .members
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let role = if member.agent_id == team.leader_id {
            labels::TEAM_LEADER
        } else {
            labels::TEAM_SUBAGENT
        };
        let model = page
            .team
            .teams
            .model_selects
            .get(&member.agent_id)
            .filter(|_| !provider_changed)
            .map(|select| {
                div()
                    .w(rems(18.0))
                    .child(
                        Select::new(&select.state)
                            .focus_ring(false)
                            .id(SharedString::from(member.agent_id.clone()))
                            .disabled(page.team.teams.busy),
                    )
                    .into_any_element()
            });
        let (toggle, panel, sets) = page.team.teams.assignments.as_ref().map_or((None, None, Vec::new()), |assignments| {
            assignments.entity.update(cx, |view, cx| {
                (
                    Some(view.permissions_toggle(&member.agent_id, &member.name, cx)),
                    view.agent_panel(&member.agent_id, cx),
                    view.agent_set_names(&member.agent_id),
                )
            })
        });
        let meta = if sets.is_empty() {
            role.to_owned()
        } else {
            labels::agent_role_permissions(role, &sets.join(labels::PERMISSION_LIST_SEPARATOR))
        };
        let trailing = div()
            .flex()
            .items_center()
            .gap_2()
            .children(model)
            .children(toggle)
            .into_any_element();
        agents = agents.child(library::list_row(
            index == 0,
            member.name.clone(),
            Some(meta.into()),
            Some(trailing),
            cx,
        ));
        agents = agents.children(panel);
    }
    let mut agent_section =
        div()
            .flex()
            .flex_col()
            .child(library::section(labels::TEAM_AGENTS, None::<Div>, agents, cx));
    if let Some(provider) = provider
        && !provider_changed
        && team.definition_available
        && page
            .team
            .teams
            .model_options
            .get(provider)
            .and_then(Option::as_ref)
            .is_none()
    {
        agent_section = agent_section.child(library::muted(labels::TEAM_MODELS_UNAVAILABLE, cx));
    }
    let skills = team.skill_ids.as_deref().unwrap_or_default();
    let skill_section = if !skills.is_empty() {
        let mut list = library::list_box(cx);
        for (index, id) in skills.iter().enumerate() {
            let skill = page.team.skills.iter().find(|skill| &skill.id == id);
            let name = skill.map_or_else(|| id.clone(), |skill| skill.name.clone());
            let meta = skill
                .and_then(|skill| skill.tokens)
                .map(|tokens| labels::workbook_tokens(tokens).into());
            list = list.child(library::list_row(index == 0, name, meta, None, cx));
        }
        Some(library::section(labels::TEAM_SKILLS, None::<Div>, list, cx))
    } else {
        None
    };
    let mut agents = Some(agent_section);
    let mut skills = skill_section;
    let mut view = div().flex().flex_col().gap(px(28.0));
    for section in TEAM_SECTION_ORDER {
        match section {
            TeamSection::Agents => view = view.children(agents.take()),
            TeamSection::Permissions => {
                view = view.children(
                    page.team
                        .teams
                        .assignments
                        .as_ref()
                        .map(|view| view.entity.clone()),
                )
            }
            TeamSection::Skills => view = view.children(skills.take()),
        }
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
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .gap_2()
                .child(labels::TEAM_LEADER)
                .child(team_picker(
                    "team-draft-leader".to_owned(),
                    leader.map_or_else(|| labels::TEAM_CHOOSE_LEADER.to_owned(), |agent| agent.name.clone()),
                    leaders,
                    active_menu,
                    cx,
                    |page, id, _| {
                        if let Some(draft) = &mut page.team.teams.draft {
                            draft.followers.remove(&id);
                            draft.leader = Some(id);
                        }
                    },
                )),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(team_picker(
                    "team-draft-followers".to_owned(),
                    labels::team_count(labels::TEAM_SUBAGENTS, draft.followers.len()),
                    followers,
                    active_menu,
                    cx,
                    |page, id, _| {
                        if let Some(draft) = &mut page.team.teams.draft
                            && !draft.followers.remove(&id)
                        {
                            draft.followers.insert(id);
                        }
                    },
                ))
                .child(team_picker(
                    "team-draft-skills".to_owned(),
                    labels::team_count(labels::TEAM_SKILLS, draft.skills.len()),
                    skills,
                    active_menu,
                    cx,
                    |page, id, _| {
                        if let Some(draft) = &mut page.team.teams.draft
                            && !draft.skills.remove(&id)
                        {
                            draft.skills.insert(id);
                        }
                    },
                )),
        )
}

/// A new team's Cancel and Create team, in the standard footer.
fn team_draft_footer(page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> library::DetailFooter {
    let ready = page
        .team
        .teams
        .draft
        .as_ref()
        .is_some_and(|draft| draft.leader.is_some());
    library::DetailFooter::new(
        library::cancel_button("team-draft-cancel")
            .on_click(cx.listener(|page, _, _, cx| { page.team.teams.draft = None; cx.notify(); })),
        library::save_button("team-draft-save").label(labels::TEAM_CREATE_GROUP).disabled(!ready)
            .on_click(cx.listener(|page, _, _, cx| {
                let Some(draft) = &page.team.teams.draft else { return; };
                let Some(leader) = page.team.agents.iter().find(|agent| Some(&agent.id) == draft.leader.as_ref()) else { return; };
                let input = json!({"leaderId":leader.id,"displayName":leader.name,"followers":draft.followers,"skills":draft.skills});
                page.team.teams.selected = Some(leader.id.clone());
                page.team_action(Some(("createCustomTeam", input)), cx);
            })))
}

/// The open team's Cancel and Save, live only while an installation or model pick is held.
fn team_group_footer(page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> library::DetailFooter {
    let state = &page.team.teams;
    let dirty = !state.busy
        && state
            .pending
            .as_ref()
            .is_some_and(|pending| Some(&pending.leader) == state.selected.as_ref());
    library::DetailFooter::new(
        library::cancel_button("team-group-cancel")
            .disabled(!dirty)
            .on_click(cx.listener(|page, _, _, cx| page.cancel_team_installation(cx))),
        library::save_button("team-group-save")
            .disabled(!dirty)
            .on_click(cx.listener(|page, _, _, cx| page.save_team_installation(cx))),
    )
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
    fn sync_team_assignments(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.team.teams;
        let key = state
            .entries
            .iter()
            .find(|team| Some(&team.leader_id) == state.selected.as_ref())
            .and_then(|team| {
                team.provider_name
                    .as_ref()
                    .map(|provider| (team.leader_id.clone(), provider.clone()))
            });
        if state.assignments.as_ref().map(|view| &view.key) == key.as_ref() {
            return;
        }
        state.assignments = key.and_then(|(team_id, provider)| {
            let domains = self.data.domains.clone()?;
            let entity = cx.new(|cx| TeamAssignments::new(team_id.clone(), provider.clone(), domains, cx));
            let watch = cx.observe(&entity, |_, _, cx| cx.notify());
            Some(TeamAssignmentView {
                key: (team_id, provider),
                entity,
                _watch: watch,
            })
        });
    }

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
            let store = domains.store;
            let warning = if let Some((name, input)) = operation {
                let reply = dispatch(requests.clone(), name, input).await?;
                // This change rewrote the catalog, so the store's held copy is read again.
                store.invalidate_global(GlobalUnit::DiscussCatalog);
                reply
                    .get("warnings")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|rows| !rows.is_empty())
            } else {
                false
            };
            let catalog = store
                .query_global(GlobalUnit::DiscussCatalog, "listTeamCatalog", |requests| {
                    dispatch(requests, "listTeamCatalog", json!({}))
                })
                .await?;
            let catalog: TeamsCatalog = from_value(catalog.as_ref().clone())?;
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
                        state.write_failed();
                        tracing::warn!(%error, "Workshop team operation failed");
                    }
                    Err(error) => {
                        state.write_failed();
                        tracing::warn!(%error, "Workshop team task failed");
                    }
                }
                page.sync_team_assignments(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Holds an installation or model pick for the open team until Save.
    fn stage_team_installation(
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
        let pending = state
            .pending
            .as_ref()
            .filter(|pending| pending.leader == team.leader_id);
        let base_provider = pending.map_or(team.provider_name.as_ref(), |pending| Some(&pending.provider));
        let mut overrides = if base_provider == Some(&provider) {
            pending.map_or_else(
                || team.member_overrides.clone().unwrap_or_default(),
                |pending| pending.overrides.clone(),
            )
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
        self.team.teams.pending = Some(TeamPending {
            leader: team.leader_id.clone(),
            provider,
            overrides,
        });
        cx.notify();
    }

    /// Saves the open team's held installation and model picks.
    fn save_team_installation(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.team.teams;
        let Some(pending) = state.pending.take() else { return };
        let Some(team) = state
            .entries
            .iter()
            .find(|team| team.leader_id == pending.leader)
        else {
            return;
        };
        let operation = if team.provider_name.is_some() {
            "editTeam"
        } else {
            "installTeam"
        };
        let input = json!({"leaderId":team.leader_id,"providerName":pending.provider,"memberOverrides":pending.overrides,"themeColor":team.theme_color});
        self.team_action(Some((operation, input)), cx);
    }

    /// Drops the held picks; the model pickers rebuild from what is saved.
    fn cancel_team_installation(&mut self, cx: &mut Context<Self>) {
        self.team.teams.pending = None;
        self.team.teams.model_selects.clear();
        cx.notify();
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
    /// A skill's estimated size across its files; agents carry none.
    pub(super) tokens: Option<usize>,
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
    new_menu_open: bool,
    pub(super) builtin: BuiltinState,
    pub(super) editor: EditorState,
    generation: u64,
    pub(super) loading: bool,
    pub(super) failed: bool,
    error: Option<TeamError>,
}

impl TeamState {
    /// Forgets the open entry, as switching between Team's tabs does.
    pub(in crate::workshop) fn clear_selection(&mut self) {
        self.selected = None;
        self.new_menu_open = false;
    }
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
                tokens: None,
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
                tokens: Some(
                    entry
                        .bundle
                        .iter()
                        .map(|file| estimate_tokens(file.contents))
                        .sum(),
                ),
            })
            .collect();
        Self {
            teams: TeamsState::default(),
            agents,
            skills,
            responses: ResponseState::default(),
            selected: None,
            pending_dialog: None,
            new_menu_open: false,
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
struct CustomSkillOutput {
    skill: CustomSkillFiles,
}

#[derive(Deserialize)]
struct CustomSkillFiles {
    files: Vec<CustomSkillFile>,
}

#[derive(Deserialize)]
struct CustomSkillFile {
    contents: String,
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
            tokens: None,
        })
        .collect()
}

async fn read_custom(context: BusRpcContext) -> Result<(Vec<LibraryEntry>, Vec<LibraryEntry>), TeamError> {
    let (agents, skills) = tokio::join!(
        dispatch(context.clone(), "listCustomAgents", json!({})),
        dispatch(context.clone(), "listCustomSkills", json!({})),
    );
    let agents: CustomEntries = from_value(agents?)?;
    let skills: CustomEntries = from_value(skills?)?;
    let mut skills = custom_entries(skills.entries, EntryKind::Skill);
    // Corv lists custom skills without their files, so each one is read once for its size.
    for skill in &mut skills {
        let read = dispatch(context.clone(), "getCustomSkill", json!({"skillId": skill.id})).await;
        skill.tokens = read
            .ok()
            .and_then(|value| from_value::<CustomSkillOutput>(value).ok())
            .map(|output| {
                output
                    .skill
                    .files
                    .iter()
                    .map(|file| estimate_tokens(&file.contents))
                    .sum()
            });
    }
    Ok((custom_entries(agents.entries, EntryKind::Agent), skills))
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

fn team_role_pill(leader: bool, cx: &App) -> library::CardPill {
    let (label, tone) = if leader {
        (labels::TEAM_LEADER, library::PillTone::Blue)
    } else {
        (labels::TEAM_ROLE_FOLLOWER, library::PillTone::Grape)
    };
    library::pill(label, tone, cx)
}

fn new_asset_menu(segment: TeamSegment, open: bool, cx: &Context<WorkshopPage>) -> Popover {
    let page = cx.weak_entity();
    let owner = page.clone();
    Popover::new("team-new-asset")
        .anchor(Anchor::TopRight)
        .open(open)
        .on_open_change(move |open, _, cx| {
            let _ = owner.update(cx, |page, cx| {
                page.team.new_menu_open = *open;
                cx.notify();
            });
        })
        .trigger(library::new_button(
            "team-new",
            if segment == TeamSegment::Agents {
                labels::TEAM_NEW_AGENT
            } else {
                labels::TEAM_NEW_SKILL
            },
        ))
        .content(move |_, _, _| {
            let mut menu = div().flex().flex_col().gap_1();
            for (id, label, mode) in [
                ("team-scratch", labels::TEAM_FROM_SCRATCH, PendingDialog::New),
                ("team-url", labels::TEAM_FROM_URL, PendingDialog::Import),
            ] {
                let page = page.clone();
                menu = menu.child(
                    Button::new(id)
                        .ghost()
                        .label(label)
                        .on_click(move |_, window, cx| {
                            let _ = page.update(cx, |page, cx| {
                                page.team.new_menu_open = false;
                                page.team.pending_dialog = Some(mode);
                                import::open(page, window, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            menu.into_any_element()
        })
}

impl WorkshopPage {
    fn remove_custom_asset(&mut self, entry: &LibraryEntry, cx: &mut Context<Self>) {
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let id = entry.id.clone();
        let kind = entry.kind;
        let (operation, payload) = match kind {
            EntryKind::Agent => ("deleteCustomAgent", json!({"agentId": id})),
            EntryKind::Skill => ("deleteCustomSkill", json!({"skillId": id})),
        };
        let task = domains
            .runtime
            .spawn(dispatch(domains.requests, operation, payload));
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                match result.map_err(TeamError::from).and_then(|result| result) {
                    Ok(_) => {
                        if page.team.selected.as_ref().is_some_and(|entry| {
                            entry.origin == EntryOrigin::Custom && entry.kind == kind && entry.id == id
                        }) {
                            page.team.selected = None;
                        }
                        page.refresh_team(cx);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "Could not remove Workshop asset");
                        page.team.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

pub(super) fn render(segment: TeamSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    if segment == TeamSegment::Teams {
        return render_teams(page, cx);
    }
    if segment == TeamSegment::Responses {
        return responses::render(page, cx);
    }
    let Some(search) = page.library_search() else {
        return div();
    };
    let query = search.read(cx).value().trim().to_lowercase();
    let create = new_asset_menu(segment, page.team.new_menu_open, cx);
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
    let mut cards = page.library_cards();
    let mut matches = 0;
    let mut face = None;
    for (entry, leader, member) in entries.iter().copied() {
        let chosen = page.team.selected.as_ref().is_some_and(|selected| {
            selected.kind == entry.kind && selected.origin == entry.origin && selected.id == entry.id
        });
        let selected = entry.clone();
        let key = [
            if entry.origin == EntryOrigin::BuiltIn {
                "builtin:"
            } else {
                "custom:"
            },
            &entry.id,
        ]
        .concat();
        let name = entry.name.clone();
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
        // A skill's subtitle is its size; an agent's is its origin and role. A customized built-in says so.
        let meta = match (entry.kind, entry.tokens) {
            (EntryKind::Skill, Some(tokens)) => labels::workbook_tokens(tokens),
            _ => meta,
        };
        let meta = if entry.customized {
            labels::team_customized(&meta)
        } else {
            meta
        };
        let badge = if leader || member {
            team_role_pill(leader, cx)
        } else {
            let (label, tone) = match entry.origin {
                EntryOrigin::BuiltIn => (labels::TEAM_BUILT_IN, library::PillTone::Green),
                EntryOrigin::Custom => (labels::TEAM_CUSTOM, library::PillTone::Cyan),
            };
            library::pill(label, tone, cx)
        };
        if !entry.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query) {
            cards.hidden(key);
            continue;
        }
        matches += 1;
        let glyph = if entry.kind == EntryKind::Agent {
            library::AGENT_GLYPH
        } else {
            library::SKILL_GLYPH
        };
        let icon = library::CardIcon::Mark(glyph);
        if chosen {
            // The header repeats the card: same mark, name, line and pill.
            let pill = if leader || member {
                team_role_pill(leader, cx)
            } else {
                let (label, tone) = match entry.origin {
                    EntryOrigin::BuiltIn => (labels::TEAM_BUILT_IN, library::PillTone::Green),
                    EntryOrigin::Custom => (labels::TEAM_CUSTOM, library::PillTone::Cyan),
                };
                library::pill(label, tone, cx)
            };
            face = Some((key.clone(), glyph, entry.name.clone(), meta.clone(), pill));
        }
        let row = library::undated_catalog_card(
            gpui::ElementId::Name(key.clone().into()),
            name,
            meta,
            chosen,
            badge,
            icon,
            cx,
        );
        let open = cx.listener(move |page, _, window, cx| {
            page.team.selected = Some(selected.clone());
            if selected.origin == EntryOrigin::BuiltIn {
                page.select_builtin(window, cx);
            } else {
                page.select_custom(window, cx);
            }
            cx.notify();
        });
        // Custom entries are the user's own: both rename and remove. A skill's rename edits its SKILL.md frontmatter
        // name; its id and folder stay. Built-ins come from the catalog.
        let menu = if entry.origin == EntryOrigin::Custom {
            let (rename_target, remove_target) = (cx.weak_entity(), cx.weak_entity());
            let (renamed, removed) = (entry.clone(), entry.clone());
            let rename = library::ItemAction::offered(move |window, cx| {
                let _ = rename_target.update(cx, |page, cx| page.rename_custom(renamed.clone(), window, cx));
            });
            library::CardMenu::new(
                rename,
                library::ItemAction::offered(move |_, cx| {
                    let _ = remove_target.update(cx, |page, cx| page.remove_custom_asset(&removed, cx));
                }),
            )
        } else {
            library::CardMenu::new(library::ItemAction::NotOffered, library::ItemAction::NotOffered)
        };
        cards.push(key, entry.name.clone(), row, open, menu);
    }
    if matches == 0 && !page.team.loading && !page.team.failed {
        let note = if query.is_empty() {
            labels::TEAM_EMPTY
        } else {
            labels::LIBRARY_NO_MATCHES
        };
        rail = rail.child(library::list_note(note, cx));
    }
    let header = face.and_then(|(key, glyph, name, meta, pill)| {
        let actions = cards.actions(&key)?;
        let header = library::DetailHeader::new(library::CardIcon::Mark(glyph), name, meta)
            .pill(pill)
            .actions(actions);
        let custom = page
            .team
            .selected
            .as_ref()
            .is_some_and(|entry| entry.origin == EntryOrigin::Custom);
        Some(match page.custom_name().filter(|_| custom) {
            Some(name) => header.name(name),
            None => header,
        })
    });
    let rail = cards.render(rail, cx);
    let mut editor = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .px_3()
        .py_4();
    let mut footer = library::DetailFooter::disabled();
    if let (Some(selected), Some(_)) = (&page.team.selected, &header) {
        let (body, actions) = if selected.origin == EntryOrigin::BuiltIn {
            builtin::render(page, selected, cx)
        } else {
            editor::render(page, selected, cx)
        };
        editor = editor.child(body);
        footer = actions;
    }
    let mut view = div().flex().flex_col().h_full().min_h_0().gap_3();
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
    if !page.team.failed && page.team.error.is_some() {
        view = view.child(
            div()
                .text_color(cx.theme().danger)
                .child(labels::TEAM_REMOVE_FAILED),
        );
    }
    view.child(library::frame(
        library::sidebar_with(
            "team-library-scroll",
            if segment == TeamSegment::Agents {
                labels::TEAM_AGENTS
            } else {
                labels::TEAM_SKILLS
            },
            create,
            Input::new(search),
            None,
            rail,
            cx,
        ),
        match header {
            None => library::empty_detail(labels::TEAM_SELECT, cx),
            Some(header)
                if page
                    .team
                    .selected
                    .as_ref()
                    .is_some_and(|entry| entry.origin == EntryOrigin::Custom) =>
            {
                library::detail_fill(header, editor, footer, cx)
            }
            Some(header) => library::detail("team-library-detail", header, editor, footer, cx),
        },
        cx,
    ))
}

// Phosphor Icons "pencil" (regular), Copyright (c) 2023 Phosphor Icons, MIT License.
