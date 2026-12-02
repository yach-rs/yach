//! Shared file reader.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, MouseMoveEvent,
    ParentElement as _, Render, Styled as _, Subscription, Window, div, px, relative,
};
use gpui_kit::base::input::{RangeDecoration, RangeDecorationStyle};
use gpui_kit::base::text::{RangeHighlight, RenderedText, TextView, TextViewState};
use gpui_kit::component::{
    ActiveTheme as _, IconName,
    input::{Editor, EditorState},
};
use hades::project::{BlameResult, BlameRun, BlameSource, BlameUnavailableReason};
use serde_json::{Map, Value};
use tokio::task::JoinHandle;

use crate::application::theme::mono_text;
use crate::components::file_viewer::language;
use crate::components::front_matter;
use crate::components::library::{self, CardIcon, Detail, DetailFooter, DetailHeader};
use crate::components::markdown;
use crate::components::rail::{rail_code_box, rail_empty, rail_failure};
use crate::components::reading_settings::{BlameAvailability, ReaderKind, ReadingSettings, ReadingSettingsInputs};
use crate::components::vault_search::VaultMatch;
use crate::labels::files_reading as labels;
use crate::settings::store::AssistantReadingSettings;

/// The host supplies the confined root and the path relative to the blame source separately.
#[derive(Clone)]
pub(crate) enum ReaderDocument {
    Vault {
        vault: Option<String>,
        path: String,
        blame_source: BlameSource,
        blame_path: String,
    },
    Repository {
        root: PathBuf,
        path: String,
        blame_source: BlameSource,
    },
}

impl ReaderDocument {
    fn path(&self) -> &str {
        match self {
            Self::Vault { path, .. } | Self::Repository { path, .. } => path,
        }
    }

    fn blame(&self) -> (BlameSource, String) {
        match self {
            Self::Vault {
                blame_source,
                blame_path,
                ..
            } => (blame_source.clone(), blame_path.clone()),
            Self::Repository { blame_source, path, .. } => (blame_source.clone(), path.clone()),
        }
    }

    fn markdown(&self) -> bool {
        Path::new(self.path())
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    }
}

pub(crate) struct Document {
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) frontmatter: Option<Map<String, Value>>,
}

#[derive(Debug)]
pub(crate) enum DocumentError {
    Unavailable,
    Failed,
    Oversized,
}
pub(crate) type DocumentLoad = Rc<dyn Fn(ReaderDocument) -> JoinHandle<Result<Document, DocumentError>>>;
pub(crate) type BlameLoad = Rc<dyn Fn(BlameSource, String) -> JoinHandle<Result<BlameResult, ()>>>;
pub(crate) struct ReaderInputs {
    pub(crate) document: DocumentLoad,
    pub(crate) blame: BlameLoad,
    pub(crate) settings: ReadingSettingsInputs,
}

enum Load<T> {
    Loading,
    Unavailable,
    Failed,
    Oversized,
    Ready(T),
}

/// A retained, scope-specific reader. The host places its detail in the shared library frame.
pub(crate) struct FileReader {
    document_load: DocumentLoad,
    blame_load: BlameLoad,
    source: Option<ReaderDocument>,
    matching: Option<VaultMatch>,
    document: Load<Document>,
    blame: Option<Load<Vec<BlameRun>>>,
    blame_unavailable: Option<&'static str>,
    generation: u64,
    blame_generation: u64,
    settings: Entity<ReadingSettings>,
    _settings_watch: Subscription,
    markdown: Option<Entity<TextViewState>>,
    markdown_watch: Option<Subscription>,
    searched: Option<RenderedText>,
    editor: Option<Entity<EditorState>>,
    editor_watch: Option<Subscription>,
    line_numbers: bool,
    wants_blame: bool,
}

impl FileReader {
    pub(crate) fn new(inputs: ReaderInputs, cx: &mut Context<Self>) -> Self {
        let settings =
            cx.new(|cx| ReadingSettings::new(inputs.settings, ReaderKind::Markdown, BlameAvailability::Available, cx));
        let values = settings.read(cx).settings().clone();
        let watch = cx.observe(&settings, |this: &mut Self, settings, cx| {
            let values = settings.read(cx).settings().clone();
            if this.line_numbers != values.show_line_numbers {
                this.line_numbers = values.show_line_numbers;
                this.editor = None;
                this.editor_watch = None;
            }
            if this.wants_blame != values.show_blame {
                this.wants_blame = values.show_blame;
                this.load_blame(cx);
            }
            cx.notify();
        });
        Self {
            document_load: inputs.document,
            blame_load: inputs.blame,
            source: None,
            matching: None,
            document: Load::Unavailable,
            blame: None,
            blame_unavailable: None,
            generation: 0,
            blame_generation: 0,
            settings,
            _settings_watch: watch,
            markdown: None,
            markdown_watch: None,
            searched: None,
            editor: None,
            editor_watch: None,
            line_numbers: values.show_line_numbers,
            wants_blame: values.show_blame,
        }
    }

    /// Open a file and discard completions belonging to the previous selection.
    pub(crate) fn open(&mut self, source: ReaderDocument, matching: Option<VaultMatch>, cx: &mut Context<Self>) {
        self.source = Some(source);
        self.matching = matching;
        self.load(cx);
    }

    /// Compose the standard header and the retained reader in a library detail pane.
    pub(crate) fn detail(reader: &Entity<Self>, cx: &App) -> Detail {
        let this = reader.read(cx);
        let Some(source) = &this.source else {
            return library::empty_detail(labels::FILE_UNAVAILABLE, cx);
        };
        let title = match &this.document {
            Load::Ready(doc) => doc.title.clone(),
            _ => Path::new(source.path())
                .file_name()
                .map_or_else(|| source.path().to_owned(), |name| name.to_string_lossy().into_owned()),
        };
        let header = DetailHeader::new(CardIcon::Glyph(IconName::FileText), title, source.path().to_owned())
            .control(this.settings.clone());
        library::detail_fill(header, reader.clone(), DetailFooter::disabled(), cx)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.source.clone() else { return };
        self.generation = self.generation.wrapping_add(1);
        self.blame_generation = self.blame_generation.wrapping_add(1);
        let generation = self.generation;
        self.document = Load::Loading;
        self.blame = None;
        self.blame_unavailable = None;
        self.markdown = None;
        self.markdown_watch = None;
        self.searched = None;
        self.editor = None;
        self.editor_watch = None;
        let kind = if source.markdown() {
            ReaderKind::Markdown
        } else {
            ReaderKind::Source
        };
        self.settings.update(cx, |settings, cx| {
            settings.set_reader(kind, BlameAvailability::Available, cx)
        });
        let task = (self.document_load)(source);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.document = match result {
                    Ok(Ok(document)) => Load::Ready(document),
                    Ok(Err(DocumentError::Unavailable)) => Load::Unavailable,
                    Ok(Err(DocumentError::Oversized)) => Load::Oversized,
                    _ => Load::Failed,
                };
                this.prepare_markdown(cx);
                this.load_blame(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn prepare_markdown(&mut self, cx: &mut Context<Self>) {
        if !self.source.as_ref().is_some_and(ReaderDocument::markdown) {
            return;
        }
        let Load::Ready(doc) = &mut self.document else { return };
        if doc.frontmatter.is_none()
            && let Some((map, body)) = front_matter::split(&doc.text)
        {
            doc.frontmatter = Some(map);
            doc.text = body.to_owned();
        }
        let text = doc.text.clone();
        let state = cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true));
        self.markdown_watch = Some(cx.observe(&state, |this: &mut Self, state, cx| {
            let snapshot = state.read(cx).rendered_text();
            if this.searched.as_ref() == Some(&snapshot) {
                return;
            }
            this.searched = Some(snapshot.clone());
            let Some(VaultMatch::Text(query)) = &this.matching else {
                return;
            };
            let ranges = match_ranges(snapshot.as_str(), query);
            let color = cx.theme().list_active;
            state.update(cx, |state, cx| {
                let _ = state.set_range_highlights(
                    ranges
                        .iter()
                        .cloned()
                        .map(|range| RangeHighlight::new(range, color)),
                    cx,
                );
                if let Some(first) = ranges.first() {
                    let _ = state.reveal_range(first.clone(), cx);
                }
            });
        }));
        self.markdown = Some(state);
    }

    fn load_blame(&mut self, cx: &mut Context<Self>) {
        self.blame_generation = self.blame_generation.wrapping_add(1);
        let generation = self.blame_generation;
        self.blame = None;
        let Some(source) = &self.source else { return };
        if !self.wants_blame || source.markdown() || !matches!(self.document, Load::Ready(_)) {
            return;
        }
        let (source, path) = source.blame();
        self.blame = Some(Load::Loading);
        let task = (self.blame_load)(source, path);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.blame_generation != generation {
                    return;
                }
                this.blame = Some(match result {
                    Ok(Ok(output)) => match output {
                        BlameResult::Runs { runs } => Load::Ready(runs),
                        BlameResult::Unavailable { reason } => {
                            let reason = blame_reason(reason);
                            this.blame_unavailable = Some(reason);
                            this.settings.update(cx, |settings, cx| {
                                settings.set_reader(
                                    ReaderKind::Source,
                                    BlameAvailability::Unavailable(reason.to_owned()),
                                    cx,
                                )
                            });
                            Load::Unavailable
                        }
                    },
                    _ => Load::Failed,
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn prepare_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(source), Load::Ready(doc)) = (&self.source, &self.document) else {
            return;
        };
        let text = doc.text.clone();
        let language = language(source.path());
        let ranges = match &self.matching {
            Some(VaultMatch::Text(query)) => match_ranges(&text, query),
            _ => Vec::new(),
        };
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(language)
                .line_number(self.line_numbers)
                .default_value(text);
            state.create_range_decorations_collection(
                ranges
                    .into_iter()
                    .map(|range| RangeDecoration::new(range).with_style(RangeDecorationStyle::Fill))
                    .collect(),
                cx,
            );
            state
        });
        self.editor_watch = Some(cx.observe(&editor, |_, _, cx| cx.notify()));
        self.editor = Some(editor);
        cx.on_next_frame(window, |_, _, cx| cx.notify());
        cx.notify();
    }

    fn gutter(&self, editor: &Entity<EditorState>, cx: &Context<Self>) -> Div {
        let mut gutter = div()
            .relative()
            .flex_none()
            .w(px(120.0))
            .h_full()
            .overflow_hidden();
        let Some(Load::Ready(runs)) = &self.blame else {
            return gutter;
        };
        let state = editor.read(cx);
        let (Some(line_height), Some(text_bounds)) = (state.line_height(), state.text_bounds()) else {
            return gutter;
        };
        let bounds = state.input_bounds();
        let height = f64::from(f32::from(bounds.size.height));
        let line_height = f64::from(f32::from(line_height));
        let offset = f64::from(f32::from(text_bounds.origin.y - bounds.origin.y));
        for run in runs {
            let mut rows = (run.first_line as usize..run.first_line.saturating_add(run.len) as usize)
                .filter_map(|line| state.display_map().buffer_line_to_display_row_range(line));
            let Some(first) = rows.next() else { continue };
            let last = rows.next_back().unwrap_or_else(|| first.clone());
            let top = offset + first.start as f64 * line_height + state.scroll_y_f64();
            let bottom = offset + last.end as f64 * line_height + state.scroll_y_f64();
            if bottom <= 0.0 || top >= height {
                continue;
            }
            let text = if run.commit_id.chars().all(|ch| ch == '0') {
                labels::NOT_COMMITTED.to_owned()
            } else {
                run.commit_id.chars().take(7).collect()
            };
            gutter = gutter.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(top.max(0.0) as f32))
                    .h(px((bottom.min(height) - top.max(0.0)) as f32))
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .px_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(mono_text(text)),
            );
        }
        gutter
    }
}

fn blame_reason(reason: BlameUnavailableReason) -> &'static str {
    match reason {
        BlameUnavailableReason::NotGitRepository => labels::BLAME_NOT_REPOSITORY,
        BlameUnavailableReason::Untracked => labels::BLAME_UNTRACKED,
        BlameUnavailableReason::Binary => labels::BLAME_BINARY,
        BlameUnavailableReason::Oversized => labels::BLAME_OVERSIZED,
    }
}

impl Render for FileReader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self
            .source
            .as_ref()
            .is_some_and(|source| !source.markdown())
            && self.editor.is_none()
            && matches!(self.document, Load::Ready(_))
        {
            let generation = self.generation;
            cx.on_next_frame(window, move |this, window, cx| {
                if this.generation == generation && this.editor.is_none() {
                    this.prepare_editor(window, cx);
                }
            });
        }
        let width = f32::from(self.settings.read(cx).settings().content_width_percent) / 100.0;
        let mut body = div().flex().flex_col().flex_1().min_h_0().min_w_0().p_3();
        match &self.document {
            Load::Loading => body = body.child(rail_empty(labels::FILE_LOADING, cx)),
            Load::Oversized => body = body.child(rail_empty(labels::FILE_OVERSIZED, cx)),
            Load::Unavailable => {
                body = body.child(rail_failure(
                    "file-reader-unavailable-retry",
                    labels::FILE_UNAVAILABLE,
                    cx.listener(|this, _, _, cx| this.load(cx)),
                    cx,
                ))
            }
            Load::Failed => {
                body = body.child(rail_failure(
                    "file-reader-retry",
                    labels::FILE_FAILED,
                    cx.listener(|this, _, _, cx| this.load(cx)),
                    cx,
                ))
            }
            Load::Ready(doc) => {
                if let Some(state) = &self.markdown {
                    let reading = AssistantReadingSettings {
                        content_width: 1.0,
                        ..Default::default()
                    };
                    let marked = match &self.matching {
                        Some(VaultMatch::FrontMatter(key)) => Some(key.as_str()),
                        _ => None,
                    };
                    let view = markdown::styled(
                        TextView::new(state)
                            .scrollable(true)
                            .on_link_click(markdown::open_web_link),
                        Some(&reading),
                    );
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .self_center()
                            .gap_3()
                            .w(relative(width))
                            .children(
                                doc.frontmatter
                                    .clone()
                                    .map(|map| front_matter::table(map, marked)),
                            )
                            .child(div().flex().flex_1().min_h_0().child(view)),
                    );
                } else if let Some(editor) = &self.editor {
                    let mut source = div().flex().flex_1().min_h_0().min_w_0();
                    if self.wants_blame && matches!(self.blame, Some(Load::Ready(_))) {
                        source = source.child(self.gutter(editor, cx));
                    }
                    source = source.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(Editor::new(editor).readonly(true).size_full()),
                    );
                    body = body.child(
                        rail_code_box(source, cx)
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .self_center()
                            .w(relative(width)),
                    );
                }
                match &self.blame {
                    Some(Load::Loading) => body = body.child(rail_empty(labels::BLAME_LOADING, cx)),
                    Some(Load::Unavailable) => {
                        body = body.child(rail_empty(
                            self.blame_unavailable
                                .unwrap_or(labels::BLAME_NOT_REPOSITORY),
                            cx,
                        ))
                    }
                    Some(Load::Failed) => {
                        body = body.child(rail_failure(
                            "file-reader-blame-retry",
                            labels::BLAME_FAILED,
                            cx.listener(|this, _, _, cx| this.load_blame(cx)),
                            cx,
                        ))
                    }
                    _ => {}
                }
            }
        }
        body.on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
            if matches!(this.blame, Some(Load::Ready(_))) {
                cx.notify();
            }
        }))
    }
}

/// Find and merge query-word matches without changing UTF-8 byte offsets.
fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for word in query.split_whitespace() {
        for (start, _) in text.char_indices() {
            let end = start.saturating_add(word.len());
            let Some(candidate) = text.get(start..end) else {
                continue;
            };
            if candidate.eq_ignore_ascii_case(word) {
                ranges.push(start..end);
            }
        }
    }
    ranges.sort_unstable_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start < last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::match_ranges;

    #[test]
    fn matching_ranges_are_utf8_byte_offsets() {
        assert_eq!(match_ranges("é hello hello", "hello"), vec![3..8, 9..14]);
        assert!(match_ranges("hello", "").is_empty());
        assert_eq!(
            match_ranges("é Worker and landing worker", "landing WORKER"),
            vec![3..9, 14..21, 22..28]
        );
        assert_eq!(match_ranges("banana", "ana nan ana"), vec![1..6]);
        assert!(match_ranges("anything", "  \t ").is_empty());
    }
}
