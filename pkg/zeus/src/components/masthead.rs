use std::io::Cursor;
use std::sync::Arc;

use chrono::DateTime;
use gif::{ColorOutput, DecodeOptions};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, PathPromptOptions, Render, RenderImage, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, img, px,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};
use image::{DynamicImage, Frame, ImageDecoder as _, ImageFormat, ImageReader, Limits};

use crate::components::marks::MarkState;
use crate::components::{Input, InputEvent, InputState};
use hades::project::canvas::{ProjectCanvasAvailability, ProjectCanvasReadiness};
use hades::project::{
    Project, ProjectChecksRead, ProjectRefComparison, ProjectTaskView, RenameProjectInput, SetProjectLogoInput,
    dispatch_rename_project,
};
use {
    crate::application::page_heading, crate::application::shell::services::DomainServices,
    crate::application::theme::mono_text, crate::application::theme::ticket_heading, crate::components::Button,
    crate::labels::dashboard as labels,
};

const MAX_LOGO_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LOGO_PIXELS_BYTES: usize = 64 * 1024 * 1024;
/// Project-scoped masthead figures and image; the figures come from the store's unit for the project.
/// The identity-only form heads project and ticket pages with the same tile and name.
pub(crate) struct Masthead {
    identity_only: bool,
    domains: Option<DomainServices>,
    /// The logo bytes the shown image was decoded from, so an unchanged logo is never decoded or cleared again.
    logo_source: Option<Arc<[u8]>>,
    project: Option<Project>,
    checks: Option<ProjectChecksRead>,
    tasks: Option<Vec<ProjectTaskView>>,
    comparison: Option<ProjectRefComparison>,
    logo: Option<Arc<RenderImage>>,
    revision: u64,
    task: Option<Task<()>>,
    chooser_revision: u64,
    chooser_task: Option<Task<()>>,
    choosing: bool,
    refused: bool,
    /// Only the project page's own identity offers renaming by clicking the name.
    renamable: bool,
    rename_open: bool,
    rename_draft: String,
    rename_input: Option<Entity<InputState>>,
    _rename_events: Option<Subscription>,
}

impl Masthead {
    /// Creates an initially unselected masthead.
    pub(crate) fn new(domains: Option<DomainServices>) -> Self {
        Self {
            identity_only: false,
            domains,
            logo_source: None,
            project: None,
            checks: None,
            tasks: None,
            comparison: None,
            logo: None,
            revision: 0,
            task: None,
            chooser_revision: 0,
            chooser_task: None,
            choosing: false,
            refused: false,
            renamable: false,
            rename_open: false,
            rename_draft: String::new(),
            rename_input: None,
            _rename_events: None,
        }
    }

    /// Creates the identity block alone, without the dashboard's figures.
    pub(crate) fn identity(domains: DomainServices) -> Self {
        Self {
            identity_only: true,
            ..Self::new(Some(domains))
        }
    }

    /// The project page's identity: clicking the name edits it in place (Enter saves, Escape cancels).
    pub(crate) fn renamable_identity(domains: DomainServices) -> Self {
        Self {
            renamable: true,
            ..Self::identity(domains)
        }
    }

    /// The shown project's unit of the store changed: takes its figures again.
    pub(crate) fn store_changed(&mut self, cx: &mut Context<Self>) {
        self.take_facts();
        cx.notify();
    }

    /// Takes the figures from the store. Nothing is read here beyond the store's own re-read of figures a
    /// change has made stale.
    fn take_facts(&mut self) {
        let (Some(domains), Some(project)) = (&self.domains, &self.project) else {
            return;
        };
        match domains.store.facts(&project.id) {
            Some(Ok(facts)) => {
                self.checks = facts.checks.clone();
                self.tasks = facts.routines.clone();
                self.comparison = facts.comparison.clone();
            }
            Some(Err(())) => {
                self.checks = None;
                self.tasks = None;
                self.comparison = None;
            }
            None => {}
        }
    }

    fn logo_bytes(&self) -> Option<Arc<[u8]>> {
        self.project.as_ref()?.local_binding.as_ref()?.logo.clone()
    }

    /// The project's abbreviated path and short checked-out branch; the status bar shows them for page bars.
    pub(crate) fn location(&self) -> Option<(String, String)> {
        let project = self.project.as_ref()?;
        let branch = self
            .checks
            .as_ref()
            .map(|checks| checks.branch.as_deref().unwrap_or(labels::NO_BRANCH))
            .unwrap_or(labels::FIGURE_UNAVAILABLE);
        let path = project
            .local_binding
            .as_ref()
            .and_then(|binding| binding.root.as_ref())
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| labels::FIGURE_UNAVAILABLE.to_owned());
        let home = dirs::home_dir().map(|path| path.to_string_lossy().into_owned());
        Some((
            labels::display_path(&path, home.as_deref()),
            labels::short_ref(branch).to_owned(),
        ))
    }

    /// Shows `project`, re-reading its facts when it is unchanged so a domain generation refreshes them.
    pub(crate) fn sync(&mut self, project: Project, cx: &mut Context<Self>) {
        if self.project.as_ref() == Some(&project) {
            self.refresh(cx);
        } else {
            self.set_project(Some(project), cx);
        }
    }

    /// Changes the selected project, including updated machine-local binding facts.
    pub(crate) fn set_project(&mut self, project: Option<Project>, cx: &mut Context<Self>) {
        if self.project != project {
            self.chooser_revision = self.chooser_revision.wrapping_add(1);
            self.chooser_task = None;
            self.choosing = false;
            self.refused = false;
            let other = self.project.as_ref().map(|project| &project.id) != project.as_ref().map(|project| &project.id);
            self.project = project;
            if other {
                self.checks = None;
                self.tasks = None;
                self.comparison = None;
            }
            // The shown image stays while the logo is unchanged, so a changed record never blanks it.
            if self.logo_bytes() != self.logo_source {
                self.logo = None;
                self.logo_source = None;
            }
            self.refresh(cx);
        }
    }

    /// Takes the figures from the store and decodes the logo when it changed.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.take_facts();
        cx.notify();
        let source = self.logo_bytes();
        if source == self.logo_source {
            return;
        }
        let Some((domains, project)) = self.domains.clone().zip(self.project.clone()) else {
            return;
        };
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        let task = domains.runtime.spawn_blocking(move || load_logo(&project));
        self.task = Some(cx.spawn(async move |weak, cx| {
            let logo = task.await.ok().flatten();
            let _ = weak.update(cx, |view, cx| {
                if view.revision == revision {
                    view.logo = logo;
                    view.logo_source = source;
                    cx.notify();
                }
            });
        }));
    }

    fn open_chooser(&mut self, cx: &mut Context<Self>) {
        if self.choosing {
            return;
        }
        let (Some(domains), Some(project)) = (self.domains.clone(), self.project.as_ref()) else {
            return;
        };
        let project_id = project.id.clone();
        self.chooser_revision = self.chooser_revision.wrapping_add(1);
        let revision = self.chooser_revision;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(labels::CHOOSE_LOGO.into()),
        });
        self.choosing = true;
        self.chooser_task = Some(cx.spawn(async move |weak, cx| {
            let selection = picker.await;
            if !weak
                .update(cx, |view, _| view.chooser_revision == revision)
                .unwrap_or(false)
            {
                return;
            }
            let result = match selection {
                Ok(Ok(None)) => None,
                Ok(Ok(Some(paths))) if paths.is_empty() => None,
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let path = paths[0].clone();
                    let service = domains.project.clone();
                    Some(
                        domains
                            .runtime
                            .spawn(async move {
                                service
                                    .set_project_logo(SetProjectLogoInput {
                                        project_id,
                                        logo_path: Some(path),
                                    })
                                    .await
                            })
                            .await,
                    )
                }
                _ => {
                    let _ = weak.update(cx, |view, cx| {
                        if view.chooser_revision == revision {
                            view.choosing = false;
                            view.refused = true;
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = weak.update(cx, |view, cx| {
                if view.chooser_revision != revision {
                    return;
                }
                view.choosing = false;
                match result {
                    Some(Ok(Ok(output))) => {
                        view.project = Some(output.project);
                        view.refused = false;
                        view.refresh(cx);
                    }
                    Some(_) => view.refused = true,
                    None => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The project name; on a renamable identity a click edits it in place, as the ticket title does.
    fn name_element(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.renamable {
            return ticket_heading(name).into_any_element();
        }
        if self.rename_open {
            let input = self.rename_input(name, window, cx);
            input.update(cx, |state, cx| state.focus(window, cx));
            return div()
                .w(px(360.0))
                .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        view.close_rename();
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    Input::new(&input)
                        .focus_bordered(false)
                        .aria_label(labels::RENAME_PROJECT),
                )
                .into_any_element();
        }
        div()
            .id("project-name")
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::new(labels::RENAME_PROJECT).build(window, cx))
            .min_w_0()
            .truncate()
            .child(ticket_heading(name))
            .on_click(cx.listener(|view, _, _, cx| {
                view.rename_open = true;
                cx.notify();
            }))
            .into_any_element()
    }

    /// The rename input, reset to the current name each time renaming opens.
    fn rename_input(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.rename_input {
            return input.clone();
        }
        self.rename_draft = name.clone();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(name, window, cx);
            state
        });
        self._rename_events = Some(cx.subscribe(&input, |view, input, event: &InputEvent, cx| match event {
            InputEvent::Change => view.rename_draft = input.read(cx).value().to_string(),
            InputEvent::PressEnter { .. } => view.rename(cx),
            _ => {}
        }));
        self.rename_input = Some(input.clone());
        input
    }

    fn close_rename(&mut self) {
        self.rename_open = false;
        self.rename_input = None;
        self._rename_events = None;
    }

    /// Saves the drafted name; an empty or unchanged draft simply closes the editor. The store follows the
    /// project's `ProjectRenamed` broadcast.
    fn rename(&mut self, cx: &mut Context<Self>) {
        self.close_rename();
        let name = std::mem::take(&mut self.rename_draft).trim().to_owned();
        let (Some(domains), Some(project)) = (self.domains.clone(), self.project.as_ref()) else {
            return;
        };
        if name.is_empty() || project.name == name {
            cx.notify();
            return;
        }
        let project_id = project.id.clone();
        let requests = domains.requests.clone();
        domains.runtime.spawn(async move {
            if let Err(error) = dispatch_rename_project(&requests, RenameProjectInput { project_id, name }).await {
                tracing::warn!(%error, "The project could not be renamed");
            }
        });
        cx.notify();
    }
}

/// Decode one bounded raster frame away from the UI executor.
fn load_logo(project: &Project) -> Option<Arc<RenderImage>> {
    let bytes = project.local_binding.as_ref()?.logo.clone()?;
    if bytes.len() as u64 > MAX_LOGO_BYTES {
        return None;
    }
    let reader = ImageReader::new(Cursor::new(&*bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) || (format == ImageFormat::Gif && !safe_gif(&bytes))
        || (format == ImageFormat::WebP && !safe_webp(&bytes))
    {
        return None;
    }
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let size = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if size == 0 || size > MAX_LOGO_PIXELS_BYTES || decoder.total_bytes() > MAX_LOGO_PIXELS_BYTES as u64 {
        return None;
    }
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(MAX_LOGO_PIXELS_BYTES as u64);
    decoder.set_limits(limits).ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let mut frame = Frame::new(image.into_rgba8());
    for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![frame])))
}

/// Validate the first GIF frame's allocation before the raster decoder reads it.
fn safe_gif(bytes: &[u8]) -> bool {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.skip_frame_decoding(true);
    let Ok(mut decoder) = options.read_info(Cursor::new(bytes)) else {
        return false;
    };
    let canvas = usize::from(decoder.width())
        .checked_mul(usize::from(decoder.height()))
        .and_then(|n| n.checked_mul(4));
    let Ok(Some(frame)) = decoder.next_frame_info() else {
        return false;
    };
    let size = usize::from(frame.width)
        .checked_mul(usize::from(frame.height))
        .and_then(|n| n.checked_mul(4));
    canvas.is_some_and(|n| n > 0 && n <= MAX_LOGO_PIXELS_BYTES)
        && size.is_some_and(|n| n > 0 && n <= MAX_LOGO_PIXELS_BYTES)
}

/// Refuse malformed animated WebP alpha frames before the decoder sees them.
fn safe_webp(bytes: &[u8]) -> bool {
    let Some(end) = webp_end(bytes) else { return false };
    let mut position = 12;
    while position < end {
        let Some((kind, start, stop, next)) = webp_chunk(bytes, position, end) else {
            return false;
        };
        if kind == b"ANMF" && !safe_webp_frame(bytes, start, stop) {
            return false;
        }
        position = next;
    }
    true
}

fn webp_end(bytes: &[u8]) -> Option<usize> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WEBP" {
        return None;
    }
    let size = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
    let end = size.checked_add(8)?;
    (end == bytes.len() && end >= 12).then_some(end)
}

fn webp_chunk(bytes: &[u8], position: usize, end: usize) -> Option<(&[u8], usize, usize, usize)> {
    let start = position.checked_add(8)?;
    if start > end {
        return None;
    }
    let kind = bytes.get(position..position + 4)?;
    let size = u32::from_le_bytes(bytes.get(position + 4..start)?.try_into().ok()?) as usize;
    let stop = start.checked_add(size)?;
    let next = stop.checked_add(size & 1)?;
    (next <= end).then_some((kind, start, stop, next))
}

fn safe_webp_frame(bytes: &[u8], start: usize, end: usize) -> bool {
    let Some(header_end) = start
        .checked_add(16)
        .filter(|end_header| *end_header <= end)
    else {
        return false;
    };
    let Some(width) = webp_u24(bytes, start + 6).and_then(|value| value.checked_add(1)) else {
        return false;
    };
    let Some(height) = webp_u24(bytes, start + 9).and_then(|value| value.checked_add(1)) else {
        return false;
    };
    let Some((kind, _, _, next)) = webp_chunk(bytes, header_end, end) else {
        return false;
    };
    if kind != b"ALPH" {
        return (kind == b"VP8 " || kind == b"VP8L") && next == end;
    }
    let Some((kind, vp8, stop, next)) = webp_chunk(bytes, next, end) else {
        return false;
    };
    if kind != b"VP8 "
        || next != end
        || vp8.checked_add(10).is_none_or(|limit| limit > stop)
        || bytes[vp8] & 1 != 0
        || bytes.get(vp8 + 3..vp8 + 6) != Some(&[0x9d, 0x01, 0x2a][..])
    {
        return false;
    }
    let actual_width = u16::from_le_bytes([bytes[vp8 + 6], bytes[vp8 + 7]]) & 0x3fff;
    let actual_height = u16::from_le_bytes([bytes[vp8 + 8], bytes[vp8 + 9]]) & 0x3fff;
    actual_width != 0 && actual_height != 0 && u32::from(actual_width) == width && u32::from(actual_height) == height
}

fn webp_u24(bytes: &[u8], offset: usize) -> Option<u32> {
    let value = bytes.get(offset..offset.checked_add(3)?)?;
    Some(u32::from(value[0]) | (u32::from(value[1]) << 8) | (u32::from(value[2]) << 16))
}

fn check_items(readiness: &ProjectCanvasReadiness) -> [(&ProjectCanvasAvailability, &'static str); 4] {
    [
        (&readiness.project_root, labels::CHECK_PROJECT_ROOT),
        (&readiness.comparison_base, labels::CHECK_COMPARISON_BASE),
        (&readiness.machine, labels::CHECK_MACHINE),
        (&readiness.network, labels::CHECK_NETWORK),
    ]
}

fn checks_value(checks: Option<&ProjectChecksRead>, cx: &Context<Masthead>) -> Div {
    let Some(checks) = checks else {
        return div().child(labels::FIGURE_UNAVAILABLE);
    };
    let items = check_items(&checks.readiness);
    let passed = items
        .iter()
        .filter(|(state, _)| matches!(state, ProjectCanvasAvailability::Available))
        .count();
    let summary = items
        .iter()
        .find(|(state, _)| !matches!(state, ProjectCanvasAvailability::Available))
        .map_or_else(
            || labels::checks_pass(passed),
            |(_, name)| labels::checks_failing(passed, name),
        );
    let marks = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .mr(px(10.0))
        .children(items.into_iter().enumerate().map(|(index, (state, name))| {
            let mark = match state {
                ProjectCanvasAvailability::Available => MarkState::Landed,
                ProjectCanvasAvailability::Invalid => MarkState::Warning,
                ProjectCanvasAvailability::NotChosen | ProjectCanvasAvailability::Unavailable => MarkState::Unavailable,
            };
            let label = labels::check_status(name, state);
            let tip = label.clone();
            mark.mark(cx)
                .id(("project-check", index))
                .size(px(8.0))
                .rounded_full()
                .focusable()
                .tab_stop(true)
                .aria_label(label)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        }));
    div().flex().items_center().child(marks).child(summary)
}

/// The project's next scheduled routine and when it fires, as the masthead and project panel show it.
pub(crate) fn next_task(tasks: Option<&[ProjectTaskView]>, cx: &App) -> Div {
    let Some(tasks) = tasks else {
        return div().child(labels::FIGURE_UNAVAILABLE);
    };
    let mut next = None;
    for task in tasks.iter().filter(|task| task.next_fire_at.is_some()) {
        let at = task
            .next_fire_at
            .as_ref()
            .and_then(|time| serde_json::to_value(time).ok())
            .and_then(|value| {
                value
                    .as_str()
                    .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            })
            .map(|time| time.timestamp_millis());
        let Some(at) = at else {
            return div().child(labels::FIGURE_UNAVAILABLE);
        };
        if next.as_ref().is_none_or(|(previous, _)| at < *previous) {
            next = Some((at, &task.name));
        }
    }
    match next {
        Some((at, name)) => div()
            .flex()
            .gap(px(4.0))
            .child(mono_text(name.clone()))
            .child(labels::next_task_time(at)),
        None => div()
            .text_color(cx.theme().muted_foreground)
            .child(labels::NONE),
    }
}

fn comparison_value(comparison: Option<&ProjectRefComparison>) -> String {
    match comparison {
        Some(ProjectRefComparison::Available { ahead, .. }) => labels::change_count(*ahead),
        Some(ProjectRefComparison::BaseUnavailable) => labels::COMPARISON_BASE_UNAVAILABLE.to_owned(),
        Some(ProjectRefComparison::BaseMissing) => labels::COMPARISON_BASE_MISSING.to_owned(),
        Some(ProjectRefComparison::UnbornHead) => labels::COMPARISON_UNBORN.to_owned(),
        Some(ProjectRefComparison::MissingRef) => labels::COMPARISON_MISSING_REF.to_owned(),
        Some(ProjectRefComparison::Truncated) => labels::COMPARISON_TRUNCATED.to_owned(),
        None => labels::FIGURE_UNAVAILABLE.to_owned(),
    }
}

fn figure(title: impl Into<SharedString>, value: Div, separated: bool, cx: &Context<Masthead>) -> Div {
    let title: SharedString = title.into();
    let mut figure = div()
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(title),
        )
        .child(div().text_size(px(16.0)).child(value));
    if separated {
        figure = figure
            .pr(px(32.0))
            .mr(px(32.0))
            .border_r_1()
            .border_color(cx.theme().border);
    }
    figure
}

impl Masthead {
    /// The project's logo, or its monogram, in a small square tile for inline buttons.
    pub(crate) fn avatar(&self, size: f32, cx: &App) -> AnyElement {
        let tile = div()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(2.0));
        if let Some(image) = &self.logo {
            return tile
                .child(img(image.clone()).size(px(size - 4.0)))
                .into_any_element();
        }
        let monogram = self
            .project
            .as_ref()
            .and_then(|project| project.name.chars().next())
            .map(|c| c.to_string())
            .unwrap_or_default();
        tile.text_size(px(size * 0.6))
            .text_color(cx.theme().muted_foreground)
            .child(monogram)
            .into_any_element()
    }
}

impl Render for Masthead {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let renamed = self
            .project
            .as_ref()
            .filter(|_| self.identity_only)
            .map(|project| project.name.clone())
            .map(|name| self.name_element(name, window, cx));
        let (Some(project), Some((path, branch))) = (&self.project, self.location()) else {
            return div();
        };
        // In a 32px page bar the tile matches the small controls beside it.
        let (tile_size, logo_size) = if self.identity_only { (22.0, 16.0) } else { (52.0, 36.0) };
        let mut tile = div()
            .size(px(tile_size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(2.0));
        if let Some(image) = &self.logo {
            tile = tile.child(img(image.clone()).size(px(logo_size)));
        } else {
            let monogram = project
                .name
                .chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_default();
            tile = tile
                .text_color(cx.theme().muted_foreground)
                .child(if self.identity_only {
                    div().text_size(px(12.0)).child(monogram).into_any_element()
                } else {
                    page_heading(monogram).into_any_element()
                });
        }
        let mut location = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .min_w_0()
            .whitespace_nowrap()
            .text_size(px(12.0))
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(mono_text(
                [path.as_str(), labels::INLINE_SEPARATOR, branch.as_str()].concat(),
            )));
        let chooser = Button::new("masthead-logo-tile")
            .ghost()
            .size(px(tile_size))
            .p_0()
            .disabled(self.choosing)
            .accessibility_label(labels::CHOOSE_LOGO)
            .when(self.identity_only && self.logo.is_none(), |button| {
                button.tooltip(labels::CHOOSE_LOGO)
            })
            .on_click(cx.listener(|view, _, _, cx| view.open_chooser(cx)))
            .child(tile);
        // In a page bar the tile alone offers the chooser; the inline link belongs to the dashboard masthead.
        if self.logo.is_none() && !self.identity_only {
            location = location
                .child(div().flex_none().child(labels::INLINE_SEPARATOR))
                .child(
                    Button::new("masthead-choose-logo")
                        .ghost()
                        .flex_none()
                        .h_auto()
                        .px(px(0.0))
                        .text_size(px(12.0))
                        .text_color(cx.theme().primary)
                        .label(labels::CHOOSE_LOGO)
                        .disabled(self.choosing)
                        .on_click(cx.listener(|view, _, _, cx| view.open_chooser(cx))),
                );
        }
        let name = if let Some(name) = renamed {
            name
        } else {
            page_heading(project.name.clone()).into_any_element()
        };
        let identity = div()
            .flex()
            .min_w_0()
            .when(!self.identity_only, |identity| identity.min_w(px(240.0)))
            .items_center()
            .gap(px(if self.identity_only { 8.0 } else { 16.0 }))
            .child(chooser)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().min_w_0().truncate().child(name))
                    // Page bars leave the path and branch to the status bar.
                    .children((!self.identity_only).then_some(location))
                    .when(self.refused, |identity| {
                        identity.child(
                            div()
                                .mt(px(4.0))
                                .text_size(px(12.0))
                                .text_color(cx.theme().muted_foreground)
                                .child(labels::LOGO_REFUSED),
                        )
                    }),
            );
        if self.identity_only {
            return identity;
        }
        let ahead_title = self
            .checks
            .as_ref()
            .map(|checks| {
                checks
                    .comparison_base
                    .as_deref()
                    .map(|base| labels::ahead_of(labels::short_ref(base)))
                    .unwrap_or_else(|| labels::COMPARISON_BASE_UNAVAILABLE.to_owned())
            })
            .unwrap_or_else(|| labels::FIGURE_UNAVAILABLE.to_owned());
        div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap_x(px(40.0))
            .gap_y(px(16.0))
            .child(identity)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_end()
                    .child(figure(
                        labels::CHECKS_ON_THIS_MACHINE,
                        checks_value(self.checks.as_ref(), cx),
                        true,
                        cx,
                    ))
                    .child(figure(
                        labels::NEXT_ROUTINE,
                        next_task(self.tasks.as_deref(), cx),
                        true,
                        cx,
                    ))
                    .child(figure(
                        ahead_title,
                        div().child(comparison_value(self.comparison.as_ref())),
                        false,
                        cx,
                    )),
            )
    }
}
