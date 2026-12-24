//! Stateless presentation of an evidenced file diff and its review notes.

use crate::application::theme::highlighted_line;
use gpui::HighlightStyle;
use gpui_kit::base::input::HighlightStyleResolver;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Div, ElementId, InteractiveElement as _, KeyDownEvent, ParentElement as _, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::ActiveTheme as _;
use hades::project::{ReviewDiffLine, ReviewDiffLineKind, ReviewDiffOutcome, ReviewHunk};
use hades::tasks::TaskId;
use hades::ticket::{FileReviewAnchor, FileReviewNote, FileReviewSide};

use crate::application::theme::mono_text;
use crate::components::layout::hint;
use crate::labels::files_review as labels;

/// A title joined by the desktop read to an already verified hunk task identity.
pub(super) struct NamedTask {
    pub stage_number: u32,
    pub task_id: TaskId,
    pub title: String,
}

/// The caller supplies only notes whose placement has been verified against current evidence.
pub(super) struct DisplayNote<'a> {
    pub note: &'a FileReviewNote,
    pub inline: bool,
}

pub(super) type OpenTask = Rc<dyn Fn(u32, TaskId, &mut Window, &mut App)>;

/// Opens several tasks together, each with its stage number.
pub(super) type OpenTasks = Rc<dyn Fn(Vec<(u32, TaskId)>, &mut Window, &mut App)>;

/// Called with the side and number of a clicked diff line.
pub(super) type LineClick = Rc<dyn Fn(FileReviewSide, u32, &mut Window, &mut App)>;

/// Presentation state for a single rendered diff.
pub(super) struct DiffDisplay<'a> {
    pub syntax: &'a [LineStyles],
    pub notes: &'a [DisplayNote<'a>],
    pub open_task: Option<OpenTask>,
    pub on_line: Option<LineClick>,
    pub focused_line: Option<(usize, FileReviewSide, u32)>,
    /// The scroll handle when this diff scrolls by itself rather than with its column.
    pub scroll: Option<&'a ScrollHandle>,
    /// Whether a scrolling diff fills its column instead of stopping at a fixed height.
    pub fill: bool,
    pub id: usize,
}

pub(super) type LineStyles = Vec<(Range<usize>, HighlightStyle)>;

/// Parse old and new hunk text separately so removed syntax cannot colour added lines.
pub(super) fn syntax(
    outcome: &ReviewDiffOutcome,
    language: &str,
    theme: &dyn HighlightStyleResolver,
) -> Vec<LineStyles> {
    let ReviewDiffOutcome::Diff(diff) = outcome else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for hunk in diff.sections.iter().flat_map(|s| &s.hunks) {
        let mut rows = vec![Vec::new(); hunk.lines.len()];
        for old in [false, true] {
            let mut source = String::new();
            let mut ranges = Vec::new();
            for (i, line) in hunk.lines.iter().enumerate() {
                if (old && line.old_line.is_none()) || (!old && line.new_line.is_none()) {
                    continue;
                }
                let start = source.len();
                source.push_str(line.text.trim_end_matches(['\r', '\n']));
                if !old || line.new_line.is_none() {
                    ranges.push((i, start..source.len()));
                }
                source.push('\n');
            }
            if ranges.is_empty() {
                continue;
            }
            let mut parser = SyntaxHighlighter::new(language);
            parser.update(None, &source.as_str().into(), None);
            let styles = parser.styles(&(0..source.len()), theme);
            for (i, r) in ranges {
                let first = styles.partition_point(|(s, _)| s.end <= r.start);
                for (s, style) in styles[first..].iter().take_while(|(s, _)| s.start < r.end) {
                    if !r.is_empty() {
                        rows[i].push((s.start.saturating_sub(r.start)..s.end.min(r.end) - r.start, *style));
                    }
                }
            }
        }
        result.extend(rows);
    }
    result
}

/// Render a single file; section names map each commit pair to its landing identity.
pub(super) fn render_diff(
    outcome: &ReviewDiffOutcome,
    section_names: &[Option<String>],
    tasks: &[NamedTask],
    display: DiffDisplay<'_>,
    cx: &App,
) -> gpui::Stateful<Div> {
    let DiffDisplay {
        syntax,
        notes,
        open_task,
        on_line,
        focused_line,
        scroll,
        fill,
        id,
    } = display;
    let mut output = div()
        .id(("feedback-diff-rows", id))
        .w_full()
        .flex()
        .flex_col()
        .map(|output| match scroll {
            Some(handle) if fill => output
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(handle),
            Some(handle) => output
                .flex_shrink_0()
                .max_h(px(600.0))
                .overflow_y_scroll()
                .track_scroll(handle),
            None => output.flex_shrink_0(),
        });
    let diff = match outcome {
        ReviewDiffOutcome::Diff(diff) => diff,
        other => {
            let message = match other {
                ReviewDiffOutcome::Binary => labels::BINARY_CHANGED,
                ReviewDiffOutcome::TooLarge | ReviewDiffOutcome::TooManyLines => labels::DIFF_TOO_LARGE,
                _ => labels::DIFF_UNAVAILABLE,
            };
            output = output.child(hint(message, cx));
            for note in notes {
                let section = match &note.note.anchor {
                    FileReviewAnchor::Line { section, .. } => section.as_deref(),
                    FileReviewAnchor::File(_) => None,
                };
                output = output.child(note_line(note.note, section, cx));
            }
            return output;
        }
    };
    if diff.sections.is_empty() || diff.sections.iter().all(|section| section.hunks.is_empty()) {
        output = output.child(hint(labels::NO_LANDED_CHANGE, cx));
    }
    let sectioned = section_names.iter().any(Option::is_some);
    if sectioned {
        output = output.child(hint(labels::PER_LANDING, cx));
    }
    let mut syntax = syntax.iter();
    let mut line_number = 0_usize;
    for (section_index, section) in diff.sections.iter().enumerate() {
        let name = section_names.get(section_index).and_then(Option::as_deref);
        if let Some(name) = name {
            output = output.child(hint(labels::landing_section(name), cx));
        }
        for (hunk_index, hunk) in section.hunks.iter().enumerate() {
            output = output.child(hunk_header(
                hunk,
                section_index,
                hunk_index,
                tasks,
                open_task.clone(),
                cx,
            ));
            for line in &hunk.lines {
                let focused = focused_line.is_some_and(|(index, side, number)| {
                    index == section_index
                        && match side {
                            FileReviewSide::Old => line.old_line == Some(number),
                            FileReviewSide::New => line.new_line == Some(number),
                        }
                });
                let line_id = ElementId::Name(
                    ["diff-line-", &id.to_string(), "-", &line_number.to_string()]
                        .concat()
                        .into(),
                );
                line_number += 1;
                output = output.child(diff_line(
                    line,
                    focused,
                    syntax.next().cloned().unwrap_or_default(),
                    line_id,
                    on_line.clone(),
                    cx,
                ));
                for note in notes
                    .iter()
                    .filter(|note| note.inline && line_matches(note.note, name, line))
                {
                    output = output.child(note_line(note.note, name, cx));
                }
            }
        }
    }
    for note in notes.iter().filter(|note| {
        !note.inline
            || !diff.sections.iter().enumerate().any(|(index, section)| {
                let name = section_names.get(index).and_then(Option::as_deref);
                section
                    .hunks
                    .iter()
                    .flat_map(|hunk| &hunk.lines)
                    .any(|line| line_matches(note.note, name, line))
            })
    }) {
        let section = match &note.note.anchor {
            FileReviewAnchor::Line { section, .. } => section.as_deref(),
            FileReviewAnchor::File(_) => None,
        };
        output = output.child(note_line(note.note, section, cx));
    }
    output
}

/// The focused line's child index in the rendered diff's scroll container.
pub(super) fn focused_row(
    outcome: &ReviewDiffOutcome,
    section_names: &[Option<String>],
    notes: &[DisplayNote<'_>],
    focus: (usize, FileReviewSide, u32),
) -> Option<usize> {
    let ReviewDiffOutcome::Diff(diff) = outcome else {
        return None;
    };
    let mut row = usize::from(diff.sections.is_empty() || diff.sections.iter().all(|section| section.hunks.is_empty()));
    row += usize::from(section_names.iter().any(Option::is_some));
    for (index, section) in diff.sections.iter().enumerate() {
        let name = section_names.get(index).and_then(Option::as_deref);
        row += usize::from(name.is_some());
        for hunk in &section.hunks {
            row += 1;
            for line in &hunk.lines {
                if index == focus.0
                    && match focus.1 {
                        FileReviewSide::Old => line.old_line == Some(focus.2),
                        FileReviewSide::New => line.new_line == Some(focus.2),
                    }
                {
                    return Some(row);
                }
                row += 1 + notes
                    .iter()
                    .filter(|note| note.inline && line_matches(note.note, name, line))
                    .count();
            }
        }
    }
    None
}

/// The row opening a hunk: its task links when it has any, otherwise a rule between hunks.
fn hunk_header(
    hunk: &ReviewHunk,
    section: usize,
    index: usize,
    tasks: &[NamedTask],
    open_task: Option<OpenTask>,
    cx: &App,
) -> Div {
    let mut header = div().w_full().flex().items_center().flex_wrap().gap_2();
    let mut seen = Vec::new();
    for task in &hunk.tasks {
        let Ok(id) = task.task_id.parse() else { continue };
        let id = TaskId(id);
        if seen.contains(&(task.stage_number, id)) {
            continue;
        }
        let title = tasks
            .iter()
            .find(|named| named.stage_number == task.stage_number && named.task_id == id)
            .map_or(labels::UNNAMED_TASK, |named| named.title.as_str())
            .to_owned();
        let Some(open) = open_task.clone() else { continue };
        seen.push((task.stage_number, id));
        let stage = task.stage_number;
        let click = open.clone();
        let key = open;
        let element_id = [
            "diff-task-",
            &section.to_string(),
            "-",
            &index.to_string(),
            "-",
            &seen.len().to_string(),
        ]
        .concat();
        header = header.child(
            div()
                .id(ElementId::Name(element_id.into()))
                .focusable()
                .tab_stop(true)
                .aria_label(title.clone())
                .cursor_pointer()
                .text_color(cx.theme().primary)
                .on_click(move |_, window, cx| click(stage, id, window, cx))
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" {
                        key(stage, id, window, cx);
                        cx.stop_propagation();
                    }
                })
                .child(title),
        );
    }
    if !seen.is_empty() {
        header.px_2().bg(cx.theme().muted)
    } else if index > 0 {
        div().w_full().h(px(1.0)).my_1().bg(cx.theme().border)
    } else {
        div()
    }
}

fn diff_line(
    line: &ReviewDiffLine,
    focused: bool,
    styles: LineStyles,
    id: ElementId,
    on_line: Option<LineClick>,
    cx: &App,
) -> gpui::Stateful<Div> {
    let mut row = div().id(id).w_full().flex().items_start();
    row = match line.kind {
        ReviewDiffLineKind::Added => row.bg(cx.theme().colors.success.opacity(0.15)),
        ReviewDiffLineKind::Removed => row.bg(cx.theme().danger.opacity(0.15)),
        ReviewDiffLineKind::Context => row,
    };
    if focused {
        row = row.relative().bg(cx.theme().primary.opacity(0.25));
    }
    let target = line
        .new_line
        .map(|number| (FileReviewSide::New, number))
        .or(line.old_line.map(|number| (FileReviewSide::Old, number)));
    if let (Some(click), Some((side, number))) = (on_line, target) {
        row = row
            .cursor_pointer()
            .on_click(move |_, window, cx| click(side, number, window, cx));
    }
    let number = |value: Option<u32>| {
        div()
            .w(px(48.0))
            .flex_shrink_0()
            .text_right()
            .text_color(cx.theme().muted_foreground)
            .child(mono_text(value.map(|n| n.to_string()).unwrap_or_default()))
    };
    let sign = match line.kind {
        ReviewDiffLineKind::Added => "+",
        ReviewDiffLineKind::Removed => "-",
        ReviewDiffLineKind::Context => " ",
    };
    row.child(number(line.old_line))
        .child(number(line.new_line))
        .child(
            div()
                .w(px(24.0))
                .flex_shrink_0()
                .text_center()
                .child(mono_text(sign)),
        )
        .child(highlighted_line(
            line.text.trim_end_matches(['\r', '\n']).to_owned(),
            styles,
            cx,
        ))
        .when(focused, |row| {
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(px(3.0))
                    .bg(cx.theme().primary),
            )
        })
}

fn line_matches(note: &FileReviewNote, name: Option<&str>, line: &ReviewDiffLine) -> bool {
    match &note.anchor {
        FileReviewAnchor::Line {
            section: anchor,
            side,
            line: number,
            ..
        } => {
            anchor.as_deref() == name
                && match side {
                    FileReviewSide::Old => line.old_line == Some(*number),
                    FileReviewSide::New => line.new_line == Some(*number),
                }
        }
        FileReviewAnchor::File(_) => false,
    }
}

pub(super) fn note_line(note: &FileReviewNote, section: Option<&str>, cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .p_2()
        .border_1()
        .border_color(cx.theme().border)
        .children(section.map(|name| hint(labels::landing_section(name), cx)))
        .child(hint(labels::note_author(&note.author).to_owned(), cx))
        .child(note.body.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hades::ticket::FileReviewUnit;

    #[test]
    fn projected_old_side_note_matches_without_current_commit_pair() {
        let note = FileReviewNote {
            anchor: FileReviewAnchor::Line {
                unit: FileReviewUnit {
                    path: "file.rs".into(),
                    source_path: None,
                },
                section: None,
                side: FileReviewSide::Old,
                line: 7,
                base_commit: "old-base".into(),
                landed_commit: "earlier-landing".into(),
            },
            body: "note".into(),
            author: "user".into(),
            at_ms: 1,
        };
        let line = ReviewDiffLine {
            kind: ReviewDiffLineKind::Removed,
            old_line: Some(7),
            new_line: None,
            text: "old".into(),
        };
        assert!(line_matches(&note, None, &line));
        assert!(!line_matches(&note, Some("another-section"), &line));
        let other = ReviewDiffLine {
            old_line: Some(8),
            ..line
        };
        assert!(!line_matches(&note, None, &other));
        let file_note = FileReviewNote {
            anchor: FileReviewAnchor::File(FileReviewUnit {
                path: "file.rs".into(),
                source_path: None,
            }),
            ..note
        };
        assert!(!line_matches(&file_note, None, &other));
    }
}
