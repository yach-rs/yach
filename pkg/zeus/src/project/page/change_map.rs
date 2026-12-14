//! Work's change map, drawn natively from the project's history read: the workspace's branches named at their
//! tips with the checked-out one marked, each commit's author and time, and the selected commit's details. It
//! paints only what fits in Work's current scroll chunk.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, ClipboardItem, Context, Div, ElementId, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, button::ButtonVariant, button::ButtonVariants as _,
    popover::Popover,
};
use hades::project::{
    CheckOutBranchInput, CreateBranchInput, DeleteBranchInput, ProjectDirtyCount, ProjectError, ProjectGitHistory,
    ProjectHistoryCommit, SetComparisonBaseInput,
};
use tokio::task::JoinHandle;

use crate::application::theme::mono_text;
use crate::components::layout;
use crate::components::rail::{rail_empty, rail_section};
use crate::components::{Button, Input, InputEvent, InputState};
use crate::labels::{canvas as canvas_labels, project_view as labels};
use crate::project::canvas::{commit_lanes, graph_edges};
use crate::project::page::ProjectView;
use hades::project::canvas::{GraphCommit, GraphLanding, GraphSummary};

/// What a branch row can do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BranchAction {
    CheckOut,
    /// `git checkout -b`: a new branch at this one's tip, checked out.
    NewBranch,
    Compare,
    CopyName,
    Delete,
}

impl BranchAction {
    fn label(self) -> &'static str {
        match self {
            Self::CheckOut => labels::BRANCH_CHECK_OUT,
            Self::NewBranch => labels::BRANCH_NEW_ITEM,
            Self::Compare => labels::BRANCH_COMPARE,
            Self::CopyName => labels::BRANCH_COPY,
            Self::Delete => labels::BRANCH_DELETE,
        }
    }
}

/// Each commit row's height; the lane marks and edges are laid out on it.
const ROW_HEIGHT: f32 = 3.0;

impl ProjectView {
    /// The change map, painting at most `room` commits, newest first.
    pub(super) fn change_map(&self, room: usize, cx: &mut Context<Self>) -> Div {
        let mut section = div().flex().flex_col().gap_3();
        let Some(context) = &self.store_context else {
            return section
                .child(layout::section_header(labels::CHANGE_MAP, cx))
                .child(layout::loading_line(labels::LOADING_CHANGE_MAP, cx));
        };
        let history = &context.history;
        let following = self.comparison_base_picker(history, cx);
        let move_here = self
            .project
            .as_ref()
            .filter(|project| {
                project
                    .local_binding
                    .as_ref()
                    .and_then(|binding| binding.root.as_ref())
                    .is_none()
            })
            .map(|_| {
                let id = self.project_id.clone();
                Button::new("project-move-here")
                    .label(labels::MOVE_HERE)
                    .outline()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(super::ProjectViewEvent::ExecuteCommand(
                            "yach.project.move-here",
                            crate::commands::CommandContext::Project(id.clone()),
                        ))
                    }))
            });
        section = section
            .child(layout::section_header_with(labels::CHANGE_MAP, Some(following), cx))
            .children(move_here)
            .child(self.branches_list(cx));
        if !history.available {
            let message = if history.branch_ref.is_none() && !history.branches.is_empty() {
                labels::CHANGE_MAP_NO_BASE
            } else {
                labels::CHANGE_MAP_UNAVAILABLE
            };
            return section.child(rail_empty(message, cx));
        }
        // Newest first across the base branch and the others, so a branch sits above where it forks.
        let mut commits = history.graph_commits.iter().collect::<Vec<_>>();
        commits.sort_by_key(|commit| std::cmp::Reverse(commit.time.unwrap_or(i64::MIN)));
        commits.truncate(room);
        if commits.is_empty() {
            return section.child(rail_empty(labels::CHANGE_MAP_EMPTY, cx));
        }
        let graph = commits
            .iter()
            .map(|commit| GraphCommit {
                id: commit.id.clone(),
                summary: if commit.summary.trim().is_empty() {
                    GraphSummary::Missing
                } else {
                    GraphSummary::Text(commit.summary.clone())
                },
                parents: commit.parents.clone(),
                landings: history
                    .landings
                    .iter()
                    .filter(|landing| landing.commit_id == commit.id)
                    .map(|landing| GraphLanding {
                        ticket: self
                            .rows
                            .iter()
                            .flatten()
                            .find(|row| row.view.ticket.id.0 == landing.ticket_id)
                            .map_or_else(|| landing.ticket_id.clone(), |row| row.view.ticket.title.clone()),
                        stage: landing.stage_number,
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        let selected = self
            .selected_commit
            .as_ref()
            .and_then(|id| commits.iter().position(|commit| &commit.id == id))
            .unwrap_or(0);
        let theme = cx.theme();
        let (muted, accent, background, hover) =
            (theme.muted_foreground, theme.primary, theme.background, theme.secondary);
        // The selected branch's commits light up: everything reachable from its tip within the map.
        let lit = self.lit_commits(&commits);
        let lanes = commit_lanes(&graph);
        let columns = lanes.iter().max().copied().unwrap_or(0) + 1;
        let mut tracks = div()
            .relative()
            .flex()
            .flex_col()
            .w(rems(columns as f32 * 1.5))
            .flex_shrink_0()
            .child(graph_edges(&graph, &lanes));
        let mut rows = div().flex().flex_col().min_w_0().flex_1();
        for (index, commit) in commits.iter().enumerate() {
            let is_selected = index == selected;
            let is_lit = lit.contains(commit.id.as_str());
            tracks = tracks.child(
                div().relative().h(rems(ROW_HEIGHT)).child(
                    div()
                        .absolute()
                        .top(rems(1.25))
                        .left(rems((lanes[index] as f32 + 0.5) * 1.5 - 0.25))
                        .size(rems(0.5))
                        .rounded_full()
                        .border_1()
                        .border_color(if is_selected || is_lit { accent } else { muted })
                        .bg(if is_selected { accent } else { background }),
                ),
            );
            let id = commit.id.clone();
            rows = rows.child(
                div()
                    .id(ElementId::Name(["change-map-", &commit.id].concat().into()))
                    .h(rems(ROW_HEIGHT))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(hover))
                    .when(!is_selected, |row| row.hover(move |row| row.bg(hover)))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.selected_commit = Some(id.clone());
                        cx.notify();
                    }))
                    .children(self.branch_chips(&commit.id, cx))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(canvas_labels::graph_summary(&graph[index].summary).to_owned()),
                    )
                    .children(graph[index].landings.iter().map(|landing| {
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(canvas_labels::graph_landing(&landing.ticket, landing.stage))
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(mono_text(commit.id.chars().take(8).collect::<String>())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(140.0))
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(commit.author.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(110.0))
                            .text_right()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(commit.time.map(labels::commit_time).unwrap_or_default()),
                    ),
            );
        }
        section.child(
            div()
                .flex()
                .items_start()
                .gap(px(24.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap_3()
                        .child(tracks)
                        .child(rows),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(self.commit_card(&graph[selected], commits[selected], cx)),
                ),
        )
    }

    fn comparison_base_picker(&self, history: &ProjectGitHistory, cx: &Context<Self>) -> impl IntoElement {
        let branch = history.branch_ref.as_deref().map(|branch| {
            branch
                .trim_start_matches("refs/heads/")
                .trim_start_matches("refs/remotes/")
        });
        let caption = labels::change_map_following(branch, history.branches.len());
        let page = cx.weak_entity();
        let choices = history
            .branches
            .iter()
            .map(|branch| branch.name.clone())
            .collect::<Vec<_>>();
        Popover::new("comparison-base")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("comparison-base-trigger")
                    .ghost()
                    .small()
                    .label(caption),
            )
            .overlay_closable(true)
            .content(move |_, _, cx| {
                let popover = cx.entity().downgrade();
                let mut menu = div()
                    .id("comparison-base-menu")
                    .flex()
                    .flex_col()
                    .min_w(px(200.0))
                    .max_h(px(320.0))
                    .overflow_y_scroll();
                for (index, branch) in std::iter::once(None)
                    .chain(choices.iter().cloned().map(Some))
                    .enumerate()
                {
                    let caption = branch
                        .clone()
                        .unwrap_or_else(|| labels::CHANGE_MAP_DEFAULT_BASE.to_owned());
                    let (page, popover) = (page.clone(), popover.clone());
                    menu = menu.child(layout::menu_item(("comparison-base-item", index), caption).on_click(
                        move |_, window, cx| {
                            let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = page.update(cx, |view, cx| view.set_comparison_base(branch.clone(), cx));
                        },
                    ));
                }
                menu
            })
    }

    fn set_comparison_base(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        let input = SetComparisonBaseInput {
            project_id: self.project_id.0.clone(),
            branch,
        };
        let service = self.domains.project.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { service.set_comparison_base(input).await.map(|_| ()) });
        self.run_branch_task(task, cx);
    }

    /// The commits reachable from the selected branch's tip among those shown; empty with no branch selected.
    fn lit_commits<'a>(&self, commits: &[&'a ProjectHistoryCommit]) -> HashSet<&'a str> {
        let mut lit = HashSet::new();
        let (Some(context), Some(selected)) = (&self.store_context, &self.selected_branch) else {
            return lit;
        };
        let Some(branch) = context
            .history
            .branches
            .iter()
            .find(|branch| &branch.name == selected)
        else {
            return lit;
        };
        let parents: HashMap<&str, &'a ProjectHistoryCommit> = commits
            .iter()
            .map(|commit| (commit.id.as_str(), *commit))
            .collect();
        let mut pending = vec![branch.commit_id.as_str()];
        while let Some(id) = pending.pop() {
            if let Some(commit) = parents.get(id)
                && lit.insert(commit.id.as_str())
            {
                pending.extend(commit.parents.iter().map(String::as_str));
            }
        }
        lit
    }

    /// The workspace's branches above the graph: name, state against the base, last commit, one suggested
    /// action and ⋯. Selecting a row lights up its lane.
    fn branches_list(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col();
        let Some(context) = &self.store_context else {
            return list;
        };
        let history = &context.history;
        if history.branches.is_empty() {
            return list;
        }
        let base = history
            .branch_ref
            .as_deref()
            .map(|base| base.trim_start_matches("refs/heads/").to_owned());
        let dirty = match context.dirty_count {
            ProjectDirtyCount::Available { files } => files,
            ProjectDirtyCount::Truncated { at_least } => at_least,
            ProjectDirtyCount::Unavailable => 0,
        };
        let theme = cx.theme();
        let (muted, border, hover, success) = (theme.muted_foreground, theme.border, theme.secondary, theme.success);
        list = list.child(rail_section(labels::BRANCHES, cx));
        let mut branches = history.branches.iter().collect::<Vec<_>>();
        // The checked-out branch first, then the base, then the rest by their newest commit.
        branches.sort_by_key(|branch| {
            (
                history.checked_out.as_deref() != Some(branch.name.as_str()),
                base.as_deref() != Some(branch.name.as_str()),
                std::cmp::Reverse(branch.tip.time.unwrap_or(i64::MIN)),
            )
        });
        for (index, branch) in branches.into_iter().enumerate() {
            let name = branch.name.clone();
            let current = history.checked_out.as_deref() == Some(branch.name.as_str());
            let is_base = base.as_deref() == Some(branch.name.as_str());
            let merged = !is_base && branch.ahead == Some(0);
            let selected = self.selected_branch.as_deref() == Some(branch.name.as_str());
            let state: AnyElement = if is_base {
                div()
                    .text_color(muted)
                    .child(labels::BRANCH_BASE)
                    .into_any_element()
            } else if merged {
                div()
                    .text_color(success)
                    .child(labels::branch_merged(base.as_deref().unwrap_or_default()))
                    .into_any_element()
            } else if let (Some(ahead), Some(behind), Some(base)) = (branch.ahead, branch.behind, &base) {
                div()
                    .text_color(muted)
                    .child(labels::branch_distance(ahead, behind, base))
                    .into_any_element()
            } else {
                div().into_any_element()
            };
            // One suggested action: Delete once merged, else Check out; none for the checked-out branch.
            let suggested = (!current).then(|| {
                let action = if merged {
                    BranchAction::Delete
                } else {
                    BranchAction::CheckOut
                };
                let name = name.clone();
                Button::new(("branch-suggested", index))
                    .outline()
                    .small()
                    .label(action.label())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        cx.stop_propagation();
                        view.branch_action(&name, action, window, cx)
                    }))
            });
            let select = name.clone();
            list = list.child(
                div()
                    .id(("branch-row", index))
                    .h(px(40.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(border)
                    .cursor_pointer()
                    .when(selected, |row| row.bg(hover))
                    .when(!selected, |row| row.hover(move |row| row.bg(hover)))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.selected_branch = (view.selected_branch.as_ref() != Some(&select)).then(|| select.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(260.0))
                            .truncate()
                            .child(mono_text(branch.name.clone())),
                    )
                    .when(current, |row| row.child(self.checked_out_tag(cx)))
                    .child(div().flex_none().text_size(px(12.0)).child(state))
                    // Uncommitted work belongs to the checked-out branch's row, as information, not a warning.
                    .when(current && dirty > 0, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(px(12.0))
                                .text_color(muted)
                                .child(Icon::new(IconName::Info).small())
                                .child(labels::branch_dirty_line(dirty)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(branch.tip.summary.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(
                                [
                                    branch.tip.author.as_str(),
                                    " · ",
                                    &branch.tip.time.map(labels::commit_time).unwrap_or_default(),
                                ]
                                .concat(),
                            ),
                    )
                    // The row's buttons act on their own; a press on them never selects the row.
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .children(suggested)
                            .child(self.branch_menu(index, &name, current, is_base, cx)),
                    ),
            );
        }
        list.children(self.branch_error.clone().map(|error| {
            div()
                .py_2()
                .text_size(px(12.0))
                .text_color(cx.theme().danger)
                .child(error)
        }))
    }

    fn checked_out_tag(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        div()
            .flex_none()
            .px(px(6.0))
            .rounded(theme.semantic_tokens().radius.sm)
            .border_1()
            .border_color(theme.primary)
            .text_size(px(12.0))
            .text_color(theme.primary)
            .child(labels::CHECKED_OUT)
    }

    /// The row's ⋯: Check out, Compare with base, Copy name, Delete branch…; protected branches offer no delete.
    fn branch_menu(
        &self,
        index: usize,
        name: &str,
        current: bool,
        is_base: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut actions = Vec::new();
        if !current {
            actions.push(BranchAction::CheckOut);
        }
        actions.push(BranchAction::NewBranch);
        if !is_base {
            actions.push(BranchAction::Compare);
        }
        actions.push(BranchAction::CopyName);
        if !current && !is_base {
            actions.push(BranchAction::Delete);
        }
        let page = cx.weak_entity();
        let name = name.to_owned();
        Popover::new(("branch-more", index))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new(("branch-more-trigger", index))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .accessibility_label(labels::BRANCH_MORE),
            )
            .overlay_closable(true)
            .content(move |_, _, cx| {
                let popover = cx.entity().downgrade();
                let mut menu = div().flex().flex_col().gap(px(2.0)).min_w(px(200.0));
                for (item, action) in actions.iter().copied().enumerate() {
                    let (page, popover, name) = (page.clone(), popover.clone(), name.clone());
                    let mut button = layout::menu_item(
                        ("branch-more-item", item),
                        if action == BranchAction::Delete {
                            labels::BRANCH_DELETE_ITEM
                        } else {
                            action.label()
                        },
                    );
                    if action == BranchAction::Delete {
                        button = button.text_color(cx.theme().danger);
                    }
                    menu = menu.child(button.on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                        let _ = page.update(cx, |view, cx| view.branch_action(&name, action, window, cx));
                    }));
                }
                menu
            })
    }

    fn branch_action(&mut self, name: &str, action: BranchAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            BranchAction::Compare => {
                self.selected_branch = Some(name.to_owned());
                cx.notify();
            }
            BranchAction::CopyName => cx.write_to_clipboard(ClipboardItem::new_string(name.to_owned())),
            BranchAction::CheckOut => self.check_out(name, window, cx),
            BranchAction::NewBranch => self.ask_new_branch(name, window, cx),
            BranchAction::Delete => self.confirm_delete(name, window, cx),
        }
    }

    /// Asks for the new branch's name, as `git checkout -b <name> <from>`; Enter or Create makes and checks it out.
    fn ask_new_branch(&mut self, from: &str, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::BRANCH_NEW_HINT));
        let page = cx.weak_entity();
        let from = from.to_owned();
        let submit = {
            let (page, from, input) = (page.clone(), from.clone(), input.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let name = input.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return;
                }
                window.close_dialog(cx);
                let _ = page.update(cx, |view, cx| view.create_branch(&name, &from, cx));
            })
        };
        let on_enter = Rc::clone(&submit);
        cx.subscribe_in(&input, window, move |_, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                on_enter(window, cx);
            }
        })
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        let title = labels::branch_new_title(&from);
        window.open_dialog(cx, move |dialog, _, _| {
            let submit = Rc::clone(&submit);
            dialog.title(title.clone()).centered().child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Input::new(&input))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("branch-new-cancel")
                                    .outline()
                                    .label(labels::BRANCH_CANCEL)
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("branch-new-create")
                                    .primary()
                                    .label(labels::BRANCH_CREATE)
                                    .on_click(move |_, window, cx| submit(window, cx)),
                            ),
                    ),
            )
        });
    }

    fn create_branch(&mut self, name: &str, from: &str, cx: &mut Context<Self>) {
        let input = CreateBranchInput {
            project_id: self.project_id.0.clone(),
            branch: name.to_owned(),
            from: from.to_owned(),
        };
        let service = self.domains.project.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { service.create_branch(input).await.map(|_| ()) });
        self.run_branch_task(task, cx);
    }

    /// Checks the branch out; with uncommitted changes it only explains that Yach won't move or discard them.
    fn check_out(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self
            .store_context
            .as_ref()
            .is_none_or(|context| !matches!(context.dirty_count, ProjectDirtyCount::Available { files: 0 }));
        if dirty {
            if !window.has_active_dialog(cx) {
                let title = labels::branch_check_out_title(name);
                window.open_alert_dialog(cx, move |alert, _, _| {
                    alert
                        .title(title.clone())
                        .description(labels::BRANCH_DIRTY_BODY)
                        .ok_text(labels::BRANCH_OK)
                });
            }
            return;
        }
        let input = CheckOutBranchInput {
            project_id: self.project_id.0.clone(),
            branch: name.to_owned(),
        };
        let service = self.domains.project.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { service.check_out_branch(input).await.map(|_| ()) });
        self.run_branch_task(task, cx);
    }

    /// Asks before deleting, listing the commits that aren't on the base.
    fn confirm_delete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(context) = &self.store_context else { return };
        let history = &context.history;
        let Some(branch) = history.branches.iter().find(|branch| branch.name == name) else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let base = history
            .branch_ref
            .as_deref()
            .map(|base| base.trim_start_matches("refs/heads/").to_owned())
            .unwrap_or_default();
        let commits = branch
            .ahead_commits
            .iter()
            .map(|commit| (commit.summary.clone(), commit.id.chars().take(8).collect::<String>()))
            .collect::<Vec<_>>();
        let body = labels::branch_delete_body(branch.ahead.unwrap_or(commits.len()), &base, &commits);
        let title = labels::branch_delete_title(name);
        let page = cx.weak_entity();
        let name = name.to_owned();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (page, name) = (page.clone(), name.clone());
            alert
                .title(title.clone())
                .description(body.clone())
                .confirm()
                .ok_text(labels::BRANCH_DELETE)
                .cancel_text(labels::BRANCH_CANCEL)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ = page.update(cx, |view, cx| view.delete(&name, cx));
                    true
                })
        });
    }

    fn delete(&mut self, name: &str, cx: &mut Context<Self>) {
        let input = DeleteBranchInput {
            project_id: self.project_id.0.clone(),
            branch: name.to_owned(),
        };
        if self.selected_branch.as_deref() == Some(name) {
            self.selected_branch = None;
        }
        let service = self.domains.project.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { service.delete_branch(input).await.map(|_| ()) });
        self.run_branch_task(task, cx);
    }

    /// Shows a failed branch action's reason under the list; success arrives as the project's change broadcast.
    fn run_branch_task(&mut self, task: JoinHandle<Result<(), ProjectError>>, cx: &mut Context<Self>) {
        self.branch_error = None;
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.branch_error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error.to_string()),
                    Err(_) => Some(labels::BRANCH_ACTION_FAILED.to_owned()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The branches whose tip is `commit`, as chips; the checked-out one is marked.
    fn branch_chips(&self, commit: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(context) = &self.store_context else {
            return Vec::new();
        };
        let history = &context.history;
        let theme = cx.theme();
        history
            .branches
            .iter()
            .filter(|branch| branch.commit_id == commit)
            .map(|branch| {
                let current = history.checked_out.as_deref() == Some(branch.name.as_str());
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px(px(6.0))
                    .rounded(theme.semantic_tokens().radius.sm)
                    .border_1()
                    .border_color(if current { theme.primary } else { theme.border })
                    .text_size(px(12.0))
                    .child(mono_text(branch.name.clone()))
                    .when(current, |chip| {
                        chip.child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(labels::CHECKED_OUT),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// The selected commit's details: subject, commit, parents, author, time and the branches at it.
    fn commit_card(
        &self,
        graph: &GraphCommit,
        commit: &hades::project::ProjectHistoryCommit,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let fact = |label: &'static str| {
            div()
                .mt_2()
                .text_size(px(12.0))
                .text_color(muted)
                .child(label)
        };
        let parents = if commit.parents.is_empty() {
            div().child(canvas_labels::GRAPH_ROOT)
        } else {
            div().flex().flex_col().children(
                commit
                    .parents
                    .iter()
                    .map(|parent| mono_text(parent.chars().take(12).collect::<String>())),
            )
        };
        let chips = self.branch_chips(&commit.id, cx);
        div()
            .w(px(360.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_4()
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .child(canvas_labels::graph_summary(&graph.summary).to_owned())
            .child(fact(canvas_labels::GRAPH_COMMIT))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(mono_text(commit.id.clone())),
            )
            .child(fact(canvas_labels::GRAPH_PARENTS))
            .child(parents)
            .when(!commit.author.is_empty(), |card| {
                card.child(fact(labels::COMMIT_AUTHOR))
                    .child(div().child(commit.author.clone()))
            })
            .children(commit.time.map(|time| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(fact(labels::COMMIT_TIME))
                    .child(labels::commit_time(time))
            }))
            .when(!chips.is_empty(), |card| {
                card.child(fact(labels::COMMIT_BRANCHES))
                    .child(div().flex().flex_wrap().gap_1().children(chips))
            })
            .children(graph.landings.iter().map(|landing| {
                div()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(canvas_labels::graph_landing(&landing.ticket, landing.stage))
            }))
    }
}
