use aves::flow::{FlowExecutionId, FlowId};
use gpui::{
    AnyElement, App, Context, Div, Entity, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity, Window,
    div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
    popover::Popover,
};
use std::process::Stdio;

use corv::DiscussSessionId;
use hades::project::ReadWorkLocationInput;
use hades::ticket::{GetJoinOutcomeInput, HandOverSessionInput, SessionDriver, TicketDetail};
use hades::utils::config::{ContinueSettings, ContinueTarget, load_continue_settings, save_continue_settings};
use {
    crate::application::shell::services::DomainServices, crate::components::Button, crate::components::layout,
    crate::labels::continue_in as labels,
};

#[derive(Clone)]
pub(crate) struct WorkLocation {
    pub project_id: String,
    pub flow_id: FlowId,
    pub execution_id: FlowExecutionId,
    pub session_id: Option<DiscussSessionId>,
    pub driver: Option<SessionDriver>,
}

impl WorkLocation {
    pub(crate) fn from_detail(project_id: String, detail: &TicketDetail) -> Option<Self> {
        let entry = detail
            .view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == detail.view.ticket.current_stage)?;
        let driver = detail
            .stages
            .as_ref()
            .and_then(|stages| {
                stages
                    .iter()
                    .find(|stage| stage.stage_number == entry.stage_number)
            })
            .and_then(|stage| stage.controller);
        if entry.session_id.is_some() && driver.is_none() {
            return None;
        }
        Some(Self {
            project_id,
            flow_id: entry.child_flow_id?,
            execution_id: entry.execution_id?,
            session_id: entry.session_id,
            driver,
        })
    }
}

/// Shared retained continuation control for ticket frames and future rows.
pub(crate) struct ContinueIn {
    domains: DomainServices,
    location: Option<WorkLocation>,
    settings: Option<ContinueSettings>,
    editor: Entity<InputState>,
    pending: bool,
    choosing: bool,
    /// Whether its accordion row in a ticket row's ⋯ menu is open.
    expanded: bool,
    error: Option<&'static str>,
    notice: Option<&'static str>,
}

impl ContinueIn {
    pub(crate) fn new(domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| InputState::new(window, cx));
        let mut view = Self {
            domains,
            location: None,
            settings: None,
            editor,
            pending: true,
            choosing: false,
            expanded: false,
            error: None,
            notice: None,
        };
        view.load(cx);
        view
    }

    pub(crate) fn set_location(&mut self, location: Option<WorkLocation>) {
        self.location = location;
    }

    /// Continue in as an accordion row of a ticket row's ⋯ menu: a header that opens to the harness, editor
    /// and forge, then "Choose where Continue goes…", with any status below.
    pub(crate) fn menu_section(entity: &Entity<Self>, cx: &App) -> AnyElement {
        let view = entity.read(cx);
        let weak = entity.downgrade();
        let toggle = weak.clone();
        let header = layout::menu_item("continue-accordion", labels::CONTINUE)
            .icon(if view.expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .disabled(view.pending || view.settings.is_none())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = toggle.update(cx, |view, cx| {
                    view.expanded = !view.expanded;
                    cx.notify();
                });
            });
        let status = view.status();
        div()
            .flex()
            .flex_col()
            .child(header)
            .when(view.expanded, |section| {
                section.child(
                    div()
                        .pl(px(16.0))
                        .child(menu_items(weak, view.choosing, view.editor.clone(), true)),
                )
            })
            .when(!status.is_empty(), |section| {
                section.child(
                    div()
                        .pl(px(16.0))
                        .flex()
                        .flex_col()
                        .text_size(px(12.0))
                        .text_color(cx.theme().muted_foreground)
                        .children(status),
                )
            })
            .into_any_element()
    }

    fn status(&self) -> Vec<&'static str> {
        self.pending
            .then_some(labels::PENDING)
            .into_iter()
            .chain(self.error)
            .chain(self.notice)
            .collect()
    }

    fn hand_over(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self
            .location
            .as_ref()
            .and_then(|location| location.session_id)
        else {
            self.error = Some(labels::NO_SESSION);
            cx.notify();
            return;
        };
        if self.location.as_ref().and_then(|location| location.driver) == Some(SessionDriver::Harness) {
            self.notice = Some(labels::HANDED_OVER);
            cx.notify();
            return;
        }
        self.pending = true;
        let ticket = self.domains.ticket.clone();
        let task = self.domains.runtime.spawn(async move {
            if ticket
                .hand_over_session(HandOverSessionInput { session_id })
                .await
                .is_err()
            {
                return None;
            }
            Some(
                ticket
                    .get_join_outcome(GetJoinOutcomeInput { session_id })
                    .await,
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.pending = false;
                match result {
                    Ok(Some(Ok(output))) => {
                        view.notice = Some(match output.outcome {
                            Some(outcome) if outcome.is_continuable() => labels::OBSERVED_JOIN,
                            Some(_) => labels::OBSERVED_FAILED,
                            None => labels::HANDED_OVER,
                        });
                    }
                    Ok(Some(Err(_))) => view.notice = Some(labels::HANDED_OVER_READ_FAILED),
                    _ => view.error = Some(labels::FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { load_continue_settings(&requests).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.pending = false;
                match result {
                    Ok(Ok(settings)) => view.settings = Some(settings),
                    _ => view.error = Some(labels::FAILED),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, settings: ContinueSettings, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let requests = self.domains.requests.clone();
        let saved = settings.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { save_continue_settings(&requests, &saved).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.pending = false;
                if matches!(result, Ok(Ok(()))) {
                    view.settings = Some(settings);
                } else {
                    view.error = Some(labels::FAILED);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose(&mut self, target: ContinueTarget, cx: &mut Context<Self>) {
        if let Some(mut settings) = self.settings.clone() {
            settings.target = target;
            self.save(settings, cx);
        }
    }

    fn save_editor(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value().to_string();
        let Ok(argv) = serde_json::from_str::<Vec<String>>(&text) else {
            self.error = Some(labels::BAD_EDITOR);
            cx.notify();
            return;
        };
        if argv.is_empty() || argv[0].trim().is_empty() || is_shell(&argv[0]) {
            self.error = Some(labels::BAD_EDITOR);
            cx.notify();
            return;
        }
        if let Some(mut settings) = self.settings.clone() {
            settings.editor_argv = argv;
            self.save(settings, cx);
        }
    }

    fn open(&mut self, target: ContinueTarget, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.error = None;
        self.notice = None;
        if target == ContinueTarget::Harness {
            self.hand_over(cx);
            return;
        }
        let Some(location) = self.location.clone() else {
            self.error = Some(labels::NO_WORKSPACE);
            cx.notify();
            return;
        };
        let Some(settings) = self.settings.clone() else {
            self.error = Some(labels::FAILED);
            cx.notify();
            return;
        };
        if target == ContinueTarget::Editor && (settings.editor_argv.is_empty() || is_shell(&settings.editor_argv[0])) {
            self.error = Some(labels::NO_EDITOR);
            cx.notify();
            return;
        }
        self.pending = true;
        let project = self.domains.project.clone();
        let task = self.domains.runtime.spawn(async move {
            let result = project
                .read_work_location(ReadWorkLocationInput {
                    project_id: location.project_id,
                    flow_id: location.flow_id,
                    execution_id: location.execution_id,
                })
                .await
                .map_err(|_| labels::FAILED)?;
            if target == ContinueTarget::Forge {
                return result
                    .remote_url
                    .filter(|url| safe_url(url))
                    .ok_or(labels::NO_FORGE)
                    .map(Some);
            }
            let path = result.workspace_path.ok_or(labels::NO_WORKSPACE)?;
            let mut command = tokio::process::Command::new(&settings.editor_argv[0]);
            command
                .args(&settings.editor_argv[1..])
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut child = command.spawn().map_err(|_| labels::FAILED)?;
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            Ok(None)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.pending = false;
                match result {
                    Ok(Ok(Some(url))) => cx.open_url(&url),
                    Ok(Ok(None)) => (),
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// The harness, editor and forge targets, then "Choose where Continue goes…" and, while choosing, the default
/// editor's command line. `quiet` draws them as ghost menu rows, as in a ticket row's ⋯ menu.
fn menu_items(weak: WeakEntity<ContinueIn>, choosing: bool, editor: Entity<InputState>, quiet: bool) -> Div {
    let row = move |id: &'static str, label: &'static str| {
        if quiet {
            layout::menu_item(id, label)
        } else {
            Button::new(id).label(label)
        }
    };
    let mut menu = div()
        .flex()
        .flex_col()
        .gap(if quiet { px(2.0) } else { px(8.0) });
    for (id, label, target) in [
        ("continue-harness", labels::HARNESS, ContinueTarget::Harness),
        ("continue-editor", labels::EDITOR, ContinueTarget::Editor),
        ("continue-forge", labels::FORGE, ContinueTarget::Forge),
    ] {
        let weak = weak.clone();
        menu = menu.child(row(id, label).on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = weak.update(cx, |view, cx| {
                if choosing {
                    view.choose(target, cx)
                } else {
                    view.open(target, cx)
                }
            });
        }));
    }
    let choose_weak = weak.clone();
    menu = menu.child(
        row("continue-choose", labels::CHOOSE).on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = choose_weak.update(cx, |view, cx| {
                view.choosing = !view.choosing;
                cx.notify();
            });
        }),
    );
    if choosing {
        menu = menu
            .child(labels::DEFAULT)
            .child(labels::EDITOR_ARGV)
            .child(Input::new(&editor))
            .child(
                Button::new("continue-save-editor")
                    .label(labels::SAVE_EDITOR)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = weak.update(cx, |view, cx| view.save_editor(cx));
                    }),
            );
    }
    menu
}

fn safe_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty()
        && authority
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b':'))
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}

fn is_shell(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    [
        "sh",
        "bash",
        "dash",
        "zsh",
        "fish",
        "cmd",
        "cmd.exe",
        "powershell",
        "powershell.exe",
        "pwsh",
        "pwsh.exe",
    ]
    .iter()
    .any(|shell| name.eq_ignore_ascii_case(shell))
}

impl Render for ContinueIn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let target = self
            .settings
            .as_ref()
            .map(|settings| settings.target)
            .unwrap_or_default();
        let weak = cx.weak_entity();
        let choosing = self.choosing;
        let editor = self.editor.clone();
        let popover = Popover::new("continue-menu")
            .trigger(
                // Overlaps the primary button's edge so the two read as one split button.
                Button::new("continue-menu-trigger")
                    .outline()
                    .small()
                    .ml(px(-1.0))
                    .icon(IconName::ChevronDown)
                    .disabled(self.pending || self.settings.is_none()),
            )
            .overlay_closable(true)
            .content(move |_, _, _| menu_items(weak.clone(), choosing, editor.clone(), false));
        let status = self.status();
        // Status floats under the button so the bar it sits in never changes height or alignment.
        div()
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .child(
                        Button::new("continue-primary")
                            .outline()
                            .small()
                            .label(labels::CONTINUE)
                            .disabled(self.pending || self.settings.is_none())
                            .on_click(cx.listener(move |view, _, _, cx| view.open(target, cx))),
                    )
                    .child(popover),
            )
            .when(!status.is_empty(), |root| {
                root.child(
                    div()
                        .absolute()
                        .top(px(28.0))
                        .right_0()
                        .flex()
                        .flex_col()
                        .items_end()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(cx.theme().muted_foreground)
                        .children(status),
                )
            })
    }
}
