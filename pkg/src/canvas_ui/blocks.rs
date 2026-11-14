use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{
    AnyElement, App, Context, IntoElement as _, ParentElement as _, Styled as _, Window, div, relative, rems, svg,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, accordion::Accordion};

use crate::application_runtime::Workspace;
use crate::application_ui::{
    CommandContext, CommandScope as RegistryScope, code_text, components::Button, labels::canvas as labels,
    registered_command, ticket_heading,
};
use crate::project::canvas::{AccordionSection, CanvasBlock, CommandCall, CommandScope, StatusKind};

use super::render::{CanvasEvent, CanvasHost, CanvasView};

// Phosphor Icons, Copyright (c) 2023 Phosphor Icons, MIT License.
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
const CHECK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M229.66,77.66l-128,128a8,8,0,0,1-11.32,0l-56-56a8,8,0,0,1,11.32-11.32L96,188.69,218.34,66.34a8,8,0,0,1,11.32,11.32Z"/></svg>"#;
const CROSS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M205.66,194.34a8,8,0,0,1-11.32,11.32L128,139.31,61.66,205.66a8,8,0,0,1-11.32-11.32L116.69,128,50.34,61.66A8,8,0,0,1,61.66,50.34L128,116.69l66.34-66.35a8,8,0,0,1,11.32,11.32L139.31,128Z"/></svg>"#;
const ACTIVE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M232,128a104,104,0,0,1-208,0c0-41,23.81-78.36,60.66-95.27a8,8,0,0,1,6.68,14.54C60.15,61.59,40,93.27,40,128a88,88,0,0,0,176,0c0-34.73-20.15-66.41-51.34-80.73a8,8,0,0,1,6.68-14.54C208.19,49.64,232,87,232,128Z"/></svg>"#;

pub(super) struct RenderState<'a> {
    pub(super) workspace: &'a Workspace,
    pub(super) context: &'a CommandContext,
    pub(super) host: &'a dyn CanvasHost,
    pub(super) read_only: bool,
    pub(super) accordion_state: &'a Rc<RefCell<HashMap<String, usize>>>,
}

/// Render only the validated tree; interaction is forwarded to the owning shell.
pub(super) fn render_block(
    block: CanvasBlock,
    path: String,
    state: &RenderState<'_>,
    window: &mut Window,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let border = theme.border;
    match block {
        CanvasBlock::SectionHeading { text } => ticket_heading(text).into_any_element(),
        CanvasBlock::Text { text } => div().child(text).into_any_element(),
        CanvasBlock::Code { text } => code_text(text).into_any_element(),
        CanvasBlock::LabelValue { label, value } => div()
            .flex()
            .gap_3()
            .child(div().text_color(muted).child(label))
            .child(value)
            .into_any_element(),
        CanvasBlock::TickedList { items } => {
            let mut list = div().flex().flex_col().gap_1();
            for item in items {
                let mark = if item.ticked {
                    status_icon(StatusKind::Passed, cx)
                } else {
                    status_icon(StatusKind::Waiting, cx)
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(mark)
                        .child(item.text),
                );
            }
            list.into_any_element()
        }
        CanvasBlock::StatusLine { status, reason } => {
            let label = match status {
                StatusKind::Passed => labels::PASSED,
                StatusKind::Failed => labels::FAILED,
                StatusKind::Running => labels::RUNNING,
                StatusKind::Waiting => labels::WAITING,
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(status_icon(status, cx))
                .child(label)
                .child(reason)
                .into_any_element()
        }
        CanvasBlock::Table { columns, rows } => {
            let mut table = div().flex().flex_col().border_1().border_color(border);
            let mut header = div().flex().bg(theme.muted);
            for column in columns {
                header = header.child(div().flex_1().p_2().child(column));
            }
            table = table.child(header);
            for row in rows {
                let mut line = div().flex().border_t_1().border_color(border);
                for cell in row {
                    line = line.child(div().flex_1().p_2().child(cell));
                }
                table = table.child(line);
            }
            table.into_any_element()
        }
        CanvasBlock::ProportionalBar {
            passed,
            failed,
            running,
            waiting,
        } => {
            let counts = [passed, failed, running, waiting];
            let total: u128 = counts.iter().map(|value| u128::from(*value)).sum();
            let colors = [theme.colors.success, theme.danger, theme.colors.info, muted];
            let mut bar = div().flex().w_full().h_2().overflow_hidden().bg(border);
            if total > 0 {
                for (count, color) in counts.into_iter().zip(colors) {
                    if count > 0 {
                        bar = bar.child(
                            div()
                                .h_full()
                                .w(relative(count as f32 / total as f32))
                                .bg(color),
                        );
                    }
                }
            }
            bar.into_any_element()
        }
        CanvasBlock::CommandButton { label, command } => command_button(
            label,
            command,
            path,
            *state.workspace,
            state.context,
            state.read_only,
            cx,
        ),
        CanvasBlock::Avatar { name, identity } => div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .rounded_full()
                    .border_1()
                    .border_color(border)
                    .p_1()
                    .child("○"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(name)
                    .child(div().text_color(muted).child(identity)),
            )
            .into_any_element(),
        CanvasBlock::CommitList { commits } => {
            let mut list = div().flex().flex_col().gap_1();
            for commit in commits {
                let mut row = div().flex().gap_2().child(commit.id);
                if let Some(summary) = commit.summary {
                    row = row.child(summary);
                }
                if let Some(has_record) = commit.has_record {
                    let record = if has_record {
                        labels::RECORD_AVAILABLE
                    } else {
                        labels::RECORD_UNAVAILABLE
                    };
                    row = row.child(div().text_color(muted).child(record));
                }
                list = list.child(row);
            }
            list.into_any_element()
        }
        CanvasBlock::LiveSession { session } => state
            .host
            .live_session(&session, window, cx)
            .unwrap_or_else(|| {
                div()
                    .text_color(muted)
                    .child(labels::SESSION_UNAVAILABLE)
                    .into_any_element()
            }),
        block @ (CanvasBlock::Row { .. } | CanvasBlock::Column { .. }) => {
            render_children(block, path, state, window, cx)
        }
        CanvasBlock::Accordion { sections } => render_accordion(sections, path, state, window, cx),
    }
}

fn status_icon(status: StatusKind, cx: &App) -> AnyElement {
    let theme = cx.theme();
    match status {
        StatusKind::Waiting => div()
            .size(rems(0.7))
            .rounded_full()
            .border_1()
            .border_color(theme.muted_foreground)
            .into_any_element(),
        other => {
            let (data, color) = match other {
                StatusKind::Passed => (CHECK, theme.colors.success),
                StatusKind::Failed => (CROSS, theme.danger),
                StatusKind::Running => (ACTIVE, theme.colors.info),
                StatusKind::Waiting => unreachable!(),
            };
            svg()
                .data(data)
                .size(rems(1.0))
                .text_color(color)
                .into_any_element()
        }
    }
}

fn render_children(
    block: CanvasBlock,
    path: String,
    state: &RenderState<'_>,
    window: &mut Window,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let (children, vertical) = match block {
        CanvasBlock::Row { children } => (children, false),
        CanvasBlock::Column { children } => (children, true),
        _ => unreachable!(),
    };
    let mut container = div().flex().gap_3();
    if vertical {
        container = container.flex_col();
    }
    for (index, child) in children.into_iter().enumerate() {
        let child_path = [path.as_str(), ".", &index.to_string()].concat();
        container = container.child(render_block(child, child_path, state, window, cx));
    }
    container.into_any_element()
}

fn render_accordion(
    sections: Vec<AccordionSection>,
    path: String,
    state: &RenderState<'_>,
    window: &mut Window,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let open = state
        .accordion_state
        .borrow()
        .get(&path)
        .copied()
        .unwrap_or(0)
        .min(sections.len() - 1);
    let accordion_state = Rc::clone(state.accordion_state);
    let weak = cx.weak_entity();
    let key = path.clone();
    let mut accordion = Accordion::new(["canvas-accordion-", &path].concat())
        .multiple(false)
        .on_toggle_click(move |indices, _, cx| {
            let selected = indices.first().copied().unwrap_or(open);
            accordion_state.borrow_mut().insert(key.clone(), selected);
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
    for (index, section) in sections.into_iter().enumerate() {
        let mut content = div().flex().flex_col().gap_3();
        for (child_index, child) in section.children.into_iter().enumerate() {
            let child_path = [path.as_str(), ".s", &index.to_string(), ".", &child_index.to_string()].concat();
            content = content.child(render_block(child, child_path, state, window, cx));
        }
        accordion = accordion.item(|item| item.title(section.title).open(index == open).child(content));
    }
    accordion.into_any_element()
}

fn command_button(
    label: String,
    call: CommandCall,
    path: String,
    workspace: Workspace,
    context: &CommandContext,
    read_only: bool,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let command = registered_command(&call.identity);
    let requested_scope = match &call.scope {
        CommandScope::Global => Some(RegistryScope::Global),
        CommandScope::Project { project_id } => context
            .project_id()
            .filter(|id| id.0 == *project_id)
            .map(|_| RegistryScope::Project),
        CommandScope::Ticket { ticket_id } => context
            .ticket_id()
            .filter(|id| id.0 == *ticket_id)
            .map(|_| RegistryScope::Ticket),
    };
    let matches_scope = match (requested_scope, command.map(|command| command.scope())) {
        (Some(RegistryScope::Global), Some(RegistryScope::Workspaces(_))) => true,
        (Some(requested), Some(registered)) => requested == registered,
        _ => false,
    };
    let available = !read_only && matches_scope && command.is_some_and(|command| command.available(workspace, context));
    let reason = if command.is_none() {
        labels::UNKNOWN_COMMAND
    } else {
        labels::UNAVAILABLE_COMMAND
    };
    let mut button = Button::new(["canvas-command-", &path].concat())
        .label(label)
        .disabled(!available)
        .outline();
    if let Some(command) = command.filter(|_| available) {
        let context = context.clone();
        button = button.on_click(
            cx.listener(move |_, _, _, cx| cx.emit(CanvasEvent::ExecuteCommand(command.id(), context.clone()))),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(button)
        .children((!available).then(|| div().text_color(cx.theme().muted_foreground).child(reason)))
        .into_any_element()
}
