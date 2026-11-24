use corv::DiscussMcpStatus;
use gpui::{AnyElement, App, Div, IntoElement, ParentElement as _, div, prelude::*, px};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};

use crate::application::theme::code_text;
use crate::labels::chat as labels;

/// One line under Session details → Problems.
pub(super) struct ProblemRow {
    pub(super) error: bool,
    pub(super) text: String,
    pub(super) method: Option<String>,
    pub(super) seen: Option<String>,
}

/// Read-only facts listed under Session details.
pub(super) struct SessionDetails {
    pub(super) problems: Vec<ProblemRow>,
    pub(super) connection: &'static str,
    pub(super) tools: Option<DiscussMcpStatus>,
    pub(super) agent: Option<String>,
    pub(super) session: String,
}

impl SessionDetails {
    pub(super) fn has_problems(&self) -> bool {
        !self.problems.is_empty()
    }

    pub(super) fn render_problems(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let any_error = self.problems.iter().any(|problem| problem.error);
        let glyph = if any_error {
            Icon::new(IconName::CircleX)
                .small()
                .text_color(theme.danger)
        } else {
            Icon::new(IconName::TriangleAlert)
                .small()
                .text_color(theme.warning)
        };
        let mut section = div().flex().flex_col().gap_1().p_2().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(glyph)
                .child(labels::DETAIL_PROBLEMS),
        );
        for problem in &self.problems {
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(problem.text.clone());
            if problem.method.is_some() || problem.seen.is_some() {
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(problem.method.clone().map(|method| {
                            div()
                                .px_1()
                                .border_1()
                                .border_color(theme.border)
                                .text_size(px(12.0))
                                .child(code_text(method))
                        }))
                        .children(problem.seen.clone().map(|seen| {
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.muted_foreground)
                                .child(seen)
                        })),
                );
            }
            section = section.child(row);
        }
        if !any_error {
            section = section.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.muted_foreground)
                    .child(labels::PROBLEMS_HARMLESS),
            );
        }
        section.child(div().h(px(1.0)).w_full().bg(theme.border))
    }

    fn tools_label(&self) -> &'static str {
        match self.tools {
            None | Some(DiscussMcpStatus::Off) => labels::TOOLS_OFF,
            Some(DiscussMcpStatus::Acp) => labels::TOOLS_NATIVE,
            Some(DiscussMcpStatus::Fallback) => labels::TOOLS_FALLBACK,
            Some(DiscussMcpStatus::Broken) => labels::TOOLS_BROKEN,
        }
    }

    /// The session's facts as labelled rows, with any problems first, for the embedded chat's menu.
    pub(super) fn render(&self, cx: &App) -> Div {
        let warning = cx.theme().warning;
        let tools = self.tools_label();
        let degraded = self.tools == Some(DiscussMcpStatus::Broken);
        let row = |key: &'static str, value: AnyElement| {
            div()
                .flex()
                .gap_3()
                .min_w_0()
                .child(div().w(px(96.0)).flex_shrink_0().child(key))
                .child(value)
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(!self.problems.is_empty(), |details| {
                details.child(self.render_problems(cx))
            })
            .p_2()
            .child(row(
                labels::DETAIL_CONNECTION,
                div().child(self.connection).into_any_element(),
            ))
            .child(row(
                labels::DETAIL_TOOLS,
                div()
                    .when(degraded, |value| value.text_color(warning))
                    .child(tools)
                    .into_any_element(),
            ))
            .children(
                self.agent
                    .clone()
                    .map(|agent| row(labels::DETAIL_HARNESS, div().child(agent).into_any_element())),
            )
            .child(row(
                labels::DETAIL_SESSION,
                div()
                    .min_w_0()
                    .truncate()
                    .child(self.session.clone())
                    .into_any_element(),
            ))
    }
}
