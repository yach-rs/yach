//! Native presentation of a plugin's own space, without an enclosing panel.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{AnyElement, App, Div, IntoElement as _, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, button::ButtonVariants as _};
use hermes::plugins::{Piece, Placeholder, PluginColor, PluginSpace, SpaceNode, Tone, pieces, plain};

use crate::components::{Button, library::IconTone};

pub(super) fn palette_tone(color: PluginColor) -> IconTone {
    match color {
        PluginColor::Cyan => IconTone::Cyan,
        PluginColor::Violet => IconTone::Violet,
        PluginColor::Yellow => IconTone::Yellow,
        PluginColor::Blue => IconTone::Blue,
        PluginColor::Orange => IconTone::Orange,
        PluginColor::Magenta => IconTone::Magenta,
        PluginColor::Red => IconTone::Red,
        PluginColor::Sky => IconTone::Sky,
        PluginColor::Text => IconTone::Text,
        PluginColor::Muted => IconTone::Muted,
        PluginColor::Green => IconTone::Green,
    }
}

/// Plugin display text with each placeholder replaced by what `fill` draws for it; an unfilled one leaves nothing.
fn filled(text: &str, fill: &impl Fn(Placeholder<'_>, &App) -> Option<AnyElement>, cx: &App) -> Div {
    let pieces = pieces(text);
    if let [Piece::Text(text)] = pieces.as_slice() {
        return div().child((*text).to_owned());
    }
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .children(pieces.into_iter().filter_map(|piece| {
            match piece {
                Piece::Text(text) => Some(text.trim())
                    .filter(|text| !text.is_empty())
                    .map(|text| div().child(text.to_owned()).into_any_element()),
                Piece::Placeholder(placeholder) => fill(placeholder, cx),
            }
        }))
}

/// Local disclosure choices, scoped to a plugin and a structural section path.
#[derive(Default)]
pub(super) struct SpaceState {
    collapsed: Rc<RefCell<HashMap<String, HashMap<String, bool>>>>,
}

/// A visible node and its structural path in the plugin's tree.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct FlatRow {
    path: String,
    depth: usize,
    node: SpaceNode,
}

fn path_at(parent: &str, index: usize) -> String {
    if parent.is_empty() {
        index.to_string()
    } else {
        [parent, ".", &index.to_string()].concat()
    }
}

/// Flatten visible nodes in tree order; collapsed section paths suppress their descendants.
pub(super) fn flatten(nodes: &[SpaceNode], collapsed: &HashSet<String>) -> Vec<FlatRow> {
    fn visit(nodes: &[SpaceNode], parent: &str, depth: usize, collapsed: &HashSet<String>, rows: &mut Vec<FlatRow>) {
        for (index, node) in nodes.iter().enumerate() {
            let path = path_at(parent, index);
            rows.push(FlatRow {
                path: path.clone(),
                depth,
                node: node.clone(),
            });
            if let SpaceNode::Section {
                children, collapsible, ..
            } = node
                && !(*collapsible && collapsed.contains(&path))
            {
                visit(children, &path, depth + 1, collapsed, rows);
            }
        }
    }
    let mut rows = Vec::new();
    visit(nodes, "", 0, collapsed, &mut rows);
    rows
}

fn seed_sections(nodes: &[SpaceNode], parent: &str, choices: &mut HashMap<String, bool>) {
    for (index, node) in nodes.iter().enumerate() {
        let path = path_at(parent, index);
        if let SpaceNode::Section {
            collapsible,
            collapsed,
            children,
            ..
        } = node
        {
            if *collapsible {
                choices.entry(path.clone()).or_insert(*collapsed);
            }
            seed_sections(children, &path, choices);
        }
    }
}

/// Render only the plugin-supplied content; the owning page retains `state`.
pub(super) fn render_space(
    space: &PluginSpace,
    state: &mut SpaceState,
    mut command_buttons: Vec<AnyElement>,
    on_action: impl Fn(&str, &str) + 'static,
    fill: impl Fn(Placeholder<'_>, &App) -> Option<AnyElement>,
    cx: &mut App,
) -> Div {
    let plugin = space.plugin_id.clone();
    let wrapper;
    let nodes = match space.nodes.as_slice() {
        nodes @ [SpaceNode::Section { collapsible: true, .. }] => nodes,
        nodes => {
            wrapper = [SpaceNode::Section {
                title: space.name.clone(),
                color: None,
                icon_color: None,
                collapsible: true,
                collapsed: false,
                children: nodes.to_vec(),
            }];
            &wrapper
        }
    };
    let collapsed = {
        let mut all = state.collapsed.borrow_mut();
        let choices = all.entry(plugin.clone()).or_default();
        seed_sections(nodes, "", choices);
        choices
            .iter()
            .filter(|(_, value)| **value)
            .map(|(key, _)| key.clone())
            .collect()
    };
    let action = Rc::new(on_action);
    let mut content = div().flex().flex_col();
    for row in flatten(nodes, &collapsed) {
        let id = ["plugin-space:", &plugin, ":", &row.path].concat();
        let line = div().flex().flex_col();
        let mut line = match row.node {
            SpaceNode::Section {
                title,
                color,
                icon_color,
                collapsible: true,
                ..
            } => {
                let is_collapsed = collapsed.contains(&row.path);
                let choices = state.collapsed.clone();
                let plugin_id = plugin.clone();
                let path = row.path.clone();
                let toggle = Rc::new(move || {
                    let mut choices = choices.borrow_mut();
                    let value = choices
                        .entry(plugin_id.clone())
                        .or_default()
                        .entry(path.clone())
                        .or_default();
                    *value = !*value;
                });
                let icon = Icon::new(if is_collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .when_some(icon_color, |icon, color| icon.text_color(palette_tone(color).color(cx)));
                let header = div().flex().items_center().child(
                    Button::new(id)
                        .ghost()
                        .small()
                        .flex_1()
                        .icon(icon)
                        .accessibility_label(plain(&title))
                        .child(
                            filled(&title, &fill, cx)
                                .w_full()
                                .when_some(color, |title, color| title.text_color(palette_tone(color).color(cx))),
                        )
                        .on_click(move |_, window, _| {
                            toggle();
                            window.refresh();
                        }),
                );
                line.child(if row.depth == 0 {
                    header.children(std::mem::take(&mut command_buttons))
                } else {
                    header
                })
            }
            SpaceNode::Section { title, color, .. } => line.child(
                filled(&title, &fill, cx)
                    .mt_2()
                    .mb_1()
                    .font_semibold()
                    .when_some(color, |title, color| title.text_color(palette_tone(color).color(cx))),
            ),
            SpaceNode::Text { text, tone, color } => {
                let color = color.map_or_else(
                    || match tone {
                        Tone::Normal => cx.theme().foreground,
                        Tone::Muted => cx.theme().muted_foreground,
                        Tone::Error => cx.theme().danger,
                    },
                    |color| palette_tone(color).color(cx),
                );
                line.child(filled(&text, &fill, cx).text_color(color))
            }
            SpaceNode::Row {
                label,
                detail,
                color,
                detail_color,
            } => line.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .py(gpui::px(2.0))
                    .text_sm()
                    .child(
                        filled(&label, &fill, cx)
                            .min_w_0()
                            .truncate()
                            .when_some(color, |label, color| label.text_color(palette_tone(color).color(cx))),
                    )
                    .children(detail.map(|detail| {
                        filled(&detail, &fill, cx)
                            .flex_none()
                            .text_color(palette_tone(detail_color.unwrap_or(PluginColor::Muted)).color(cx))
                    })),
            ),
            SpaceNode::Action {
                id: action_id,
                label,
                color,
            } => {
                let action = action.clone();
                let plugin = plugin.clone();
                line.child(
                    Button::new(id)
                        .outline()
                        .small()
                        .accessibility_label(plain(&label))
                        .child(
                            filled(&label, &fill, cx)
                                .when_some(color, |label, color| label.text_color(palette_tone(color).color(cx))),
                        )
                        .on_click(move |_, _, _| {
                            action(&plugin, &action_id);
                        }),
                )
            }
        };
        if row.depth > 0 {
            line = div().pl_4().child(line);
        }
        content = content.child(line);
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatten_respects_nested_collapses_and_order() {
        let nodes = vec![
            SpaceNode::Section {
                title: "Outer".into(),
                color: None,
                icon_color: None,
                collapsible: true,
                collapsed: false,
                children: vec![
                    SpaceNode::Text {
                        text: "Text".into(),
                        tone: Tone::Muted,
                        color: None,
                    },
                    SpaceNode::Section {
                        title: "Inner".into(),
                        color: None,
                        icon_color: None,
                        collapsible: true,
                        collapsed: false,
                        children: vec![SpaceNode::Row {
                            label: "Row".into(),
                            detail: None,
                            color: None,
                            detail_color: None,
                        }],
                    },
                ],
            },
            SpaceNode::Action {
                id: "go".into(),
                label: "Go".into(),
                color: None,
            },
        ];
        let paths = |collapsed: HashSet<String>| {
            flatten(&nodes, &collapsed)
                .into_iter()
                .map(|row| row.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(paths(HashSet::new()), ["0", "0.0", "0.1", "0.1.0", "1"]);
        assert_eq!(paths(HashSet::from(["0.1".into()])), ["0", "0.0", "0.1", "1"]);
        assert_eq!(paths(HashSet::from(["0".into()])), ["0", "1"]);
    }
}
