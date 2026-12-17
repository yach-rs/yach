//! Native presentation of a plugin's own space, without an enclosing panel.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{App, Div, ParentElement as _, Styled as _, div};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hermes::plugins::{PluginSpace, SpaceNode, Tone};

use crate::components::{Button, rail::RailRow};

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
    on_action: impl Fn(&str, &str) + 'static,
    cx: &mut App,
) -> Div {
    let plugin = space.plugin_id.clone();
    let collapsed = {
        let mut all = state.collapsed.borrow_mut();
        let choices = all.entry(plugin.clone()).or_default();
        seed_sections(&space.nodes, "", choices);
        choices
            .iter()
            .filter(|(_, value)| **value)
            .map(|(key, _)| key.clone())
            .collect()
    };
    let action = Rc::new(on_action);
    let mut content = div().flex().flex_col();
    for row in flatten(&space.nodes, &collapsed) {
        let id = ["plugin-space:", &plugin, ":", &row.path].concat();
        let line = div().flex().flex_col();
        let mut line = match row.node {
            SpaceNode::Section { title, collapsible, .. } if collapsible => {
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
                let title = if is_collapsed {
                    ["▸ ", &title].concat()
                } else {
                    ["▾ ", &title].concat()
                };
                line.child(
                    Button::new(id)
                        .ghost()
                        .small()
                        .label(title)
                        .on_click(move |_, window, _| {
                            toggle();
                            window.refresh();
                        }),
                )
            }
            SpaceNode::Section { title, .. } => line.child(title),
            SpaceNode::Text { text, tone } => {
                let color = match tone {
                    Tone::Normal => cx.theme().foreground,
                    Tone::Muted => cx.theme().muted_foreground,
                    Tone::Error => cx.theme().danger,
                };
                line.child(div().text_color(color).child(text))
            }
            SpaceNode::Row { label, detail } => {
                let mut item = RailRow::new(id, label);
                if let Some(detail) = detail {
                    item = item.meta(detail);
                }
                line.child(item.render(cx))
            }
            SpaceNode::Action { id: action_id, label } => {
                let action = action.clone();
                let plugin = plugin.clone();
                line.child(
                    Button::new(id)
                        .outline()
                        .small()
                        .label(label)
                        .on_click(move |_, _, _| {
                            action(&plugin, &action_id);
                        }),
                )
            }
        };
        for _ in 0..row.depth {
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
                collapsible: true,
                collapsed: false,
                children: vec![
                    SpaceNode::Text {
                        text: "Text".into(),
                        tone: Tone::Muted,
                    },
                    SpaceNode::Section {
                        title: "Inner".into(),
                        collapsible: true,
                        collapsed: false,
                        children: vec![SpaceNode::Row {
                            label: "Row".into(),
                            detail: None,
                        }],
                    },
                ],
            },
            SpaceNode::Action {
                id: "go".into(),
                label: "Go".into(),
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
