//! Shared Markdown front matter.

use gpui::{AnyElement, App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, relative};
use gpui_kit::component::ActiveTheme as _;
use serde_json::{Map, Value};

use crate::application::theme::mono_text;
use crate::labels::files_reading as labels;

/// Split only a complete leading YAML mapping; incomplete or invalid text stays untouched.
pub(crate) fn split(source: &str) -> Option<(Map<String, Value>, &str)> {
    let (yaml, body) = source.strip_prefix("---\n")?.split_once("\n---\n")?;
    let map = yaml_serde::from_str::<Map<String, Value>>(yaml).ok()?;
    Some((map, body.trim_start_matches('\n')))
}

/// Place a parsed front-matter table above an already configured Markdown body.
pub(crate) fn with_table(map: Option<Map<String, Value>>, marked: Option<&str>, body: AnyElement) -> AnyElement {
    match map {
        Some(map) => div()
            .flex()
            .flex_col()
            .gap_3()
            .child(table(map, marked))
            .child(body)
            .into_any_element(),
        None => body,
    }
}

/// Render an already parsed mapping, optionally marking the matching key.
pub(crate) fn table(map: Map<String, Value>, marked: Option<&str>) -> AnyElement {
    FrontMatterTable {
        map,
        marked: marked.map(str::to_owned),
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct FrontMatterTable {
    map: Map<String, Value>,
    marked: Option<String>,
}

impl RenderOnce for FrontMatterTable {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let mut table = div()
            .w_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.border);
        for (index, (key, value)) in self.map.into_iter().enumerate() {
            let mut row = div().flex().w_full().border_color(theme.border);
            if index > 0 {
                row = row.border_t_1();
            }
            if self.marked.as_deref() == Some(key.as_str()) {
                row = row.bg(theme.muted);
            }
            let mut values = div()
                .flex_1()
                .min_w_0()
                .px_3()
                .py_1()
                .flex()
                .flex_wrap()
                .gap_1();
            let items = match &value {
                Value::Array(items) => items.as_slice(),
                _ => std::slice::from_ref(&value),
            };
            for (i, item) in items.iter().take(3).enumerate() {
                if i > 0 {
                    values = values.child(", ");
                }
                let text = value_text(item);
                if text.contains('/') || text.contains('\\') {
                    values = values.child(mono_text(text));
                } else {
                    values = values.child(text);
                }
            }
            if items.len() > 3 {
                values = values.child(labels::more(items.len() - 3));
            }
            table = table.child(
                row.child(
                    div()
                        .w(relative(0.2))
                        .min_w_0()
                        .px_3()
                        .py_1()
                        .border_r_1()
                        .border_color(theme.border)
                        .text_color(theme.muted_foreground)
                        .child(key),
                )
                .child(values),
            );
        }
        table
    }
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn only_complete_leading_mapping_is_split() {
        let (map, body) = split("---\ntitle: hello\ntags: [one, two]\n---\n\nBody").unwrap();
        assert_eq!(map["title"], "hello");
        assert_eq!(body, "Body");
        assert!(split("---\ntitle: [broken\n---\nBody").is_none());
        assert!(split("---\ntitle: hello").is_none());
        assert!(split("text\n---\ntitle: hello\n---\nBody").is_none());
        assert!(split("---\n- item\n---\nBody").is_none());
    }
}
