use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use gpui::{
    EntityId, Global, ImageSource, IntoElement as _, ParentElement as _, RenderImage, Styled as _, div, img,
    swap_rgba_pa_to_bgra,
};
use gpui_kit::base::text::TextView;
use gpui_kit::component::text::{MarkdownNode, markdown_ast};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _};
use image::{Frame, RgbaImage};
use merman::{
    MermaidEngine, OperationControl, ParseOptions, ParsedDiagramRender, RenderRequest, Renderer,
    SourcePresentationConfig, SvgRequest, model::presentation::RenderSemanticModel,
};
use resvg::{
    render as render_svg,
    tiny_skia::{Pixmap, Transform},
    usvg::{FontdbResolver, ImageHrefResolver, Options, Resolvers, Tree, fontdb::Database},
};
use roxmltree::{Document, Node, ParsingOptions};
use serde_json::Value;
use smallvec::smallvec;

use crate::application::TYPOGRAPHY_PAIRINGS;
use crate::components::Button;
use crate::labels::{canvas as labels, chat as chat_labels};
use crate::settings::store::AssistantReadingSettings;

use super::markdown::{DiagramExpansion, MarkdownState, code_block_markdown, styled_source};

const MAX_ENTRIES: usize = 32;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 64 * 1024;
// Protect diagrams being rendered together, so a full viewport cannot evict and reload itself.
const RECENT_USE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MermaidKey(u64);

enum MermaidLookup {
    Ready(Arc<RenderImage>),
    Failed(MermaidFailure),
    Pending { start: bool },
}

struct CachedDiagram {
    result: Result<Arc<RenderImage>, MermaidFailure>,
    last_use: Instant,
    bytes: usize,
}

#[derive(Default)]
struct DiagramCache {
    entries: HashMap<MermaidKey, CachedDiagram>,
    in_flight: bool,
    waiting: HashSet<EntityId>,
}

impl Global for DiagramCache {}

impl DiagramCache {
    fn lookup(&mut self, key: MermaidKey) -> MermaidLookup {
        // Cache pressure is temporary. Do not extend the retry delay on each repaint.
        if self.entries.get(&key).is_some_and(|entry| {
            matches!(entry.result, Err(MermaidFailure::Budget)) && entry.last_use.elapsed() >= RECENT_USE
        }) {
            self.entries.remove(&key);
        }
        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.result.is_ok() {
                entry.last_use = Instant::now();
            }
            return match &entry.result {
                Ok(image) => MermaidLookup::Ready(Arc::clone(image)),
                Err(reason) => MermaidLookup::Failed(*reason),
            };
        }
        if !self.in_flight && self.entries.len() >= MAX_ENTRIES && !self.evict_oldest() {
            return MermaidLookup::Failed(MermaidFailure::Budget);
        }
        let start = !self.in_flight;
        self.in_flight = true;
        MermaidLookup::Pending { start }
    }

    fn publish(&mut self, key: MermaidKey, result: Result<RenderImage, MermaidFailure>) {
        self.in_flight = false;
        let bytes = result.as_ref().map_or(0, |image| {
            let size = image.size(0);
            usize::from(size.width) * usize::from(size.height) * 4
        });
        let mut result = result.map(Arc::new);
        let mut bytes = bytes;
        while self
            .entries
            .values()
            .map(|entry| entry.bytes)
            .sum::<usize>()
            + bytes
            > MAX_BYTES
        {
            if !self.evict_oldest() {
                result = Err(MermaidFailure::Budget);
                bytes = 0;
                break;
            }
        }
        self.entries.insert(
            key,
            CachedDiagram {
                result,
                last_use: Instant::now(),
                bytes,
            },
        );
    }

    fn evict_oldest(&mut self) -> bool {
        let key = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.last_use.elapsed() >= RECENT_USE
                    || matches!(entry.result, Err(reason) if !matches!(reason, MermaidFailure::Budget))
            })
            .min_by_key(|(_, entry)| (entry.result.is_ok(), entry.last_use))
            .map(|(key, _)| *key);
        key.is_some_and(|key| self.entries.remove(&key).is_some())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiagramState {
    Pending,
    Source,
    Ready,
}

struct DiagramBlock {
    offset: usize,
    closed: bool,
}

fn has_closing_fence(source: &str, value: &str) -> bool {
    // The AST already owns fence syntax and container handling. A closing fence occupies a
    // source line but not a value line; an EOF-terminated block retains its last line as code.
    let source_lines = source.lines().count();
    let value_lines = if value.is_empty() { 0 } else { value.split('\n').count() };
    let last_line = source.lines().last().unwrap_or_default();
    let marker = source
        .trim_start_matches([' ', '\t'])
        .as_bytes()
        .first()
        .copied();
    let has_fence_end = marker.is_some_and(|marker| {
        matches!(marker, b'`' | b'~')
            && last_line
                .trim_end_matches([' ', '\t'])
                .ends_with(char::from(marker))
    });
    has_fence_end && source_lines > value_lines + 1
}

fn diagram_state(closed: bool, state: MarkdownState) -> DiagramState {
    if closed {
        DiagramState::Ready
    } else if state == MarkdownState::Streaming {
        DiagramState::Pending
    } else {
        DiagramState::Source
    }
}

pub(super) fn with_diagrams(
    view: TextView,
    settings: Option<&AssistantReadingSettings>,
    expand: Option<DiagramExpansion>,
    state: MarkdownState,
) -> TextView {
    let settings = settings.cloned();
    view.markdown_block_parser(|node, context| {
        let markdown_ast::Node::Code(code) = node else {
            return None;
        };
        if code.lang.as_deref() != Some("mermaid") {
            return None;
        }
        let source = context.node_source(node)?;
        Some(
            MarkdownNode::new(
                "yach-mermaid",
                DiagramBlock {
                    offset: code.position.as_ref()?.start.offset,
                    closed: has_closing_fence(source, &code.value),
                },
            )
            .text(code.value.clone())
            .markdown(source.to_owned()),
        )
    })
    .markdown_block_renderer("yach-mermaid", move |node, window, cx| {
        let source = node.as_text();
        let Some(block) = node.data::<DiagramBlock>() else {
            return div().into_any_element();
        };
        let offset = block.offset;
        match diagram_state(block.closed, state) {
            DiagramState::Pending => return div().child(labels::MERMAID_PENDING).into_any_element(),
            DiagramState::Source => {
                return styled_source(
                    TextView::markdown(("mermaid-source", offset), code_block_markdown(Some("mermaid"), source)),
                    settings.as_ref(),
                );
            }
            DiagramState::Ready => {}
        }
        let fallback = |reason: MermaidFailure| {
            let code = code_block_markdown(Some("mermaid"), source);
            div()
                .child(reason.text())
                .child(styled_source(
                    TextView::markdown(("mermaid-source", offset), code),
                    settings.as_ref(),
                ))
                .into_any_element()
        };
        if source.len() > MAX_SOURCE_BYTES {
            return fallback(MermaidFailure::SourceSize);
        }
        let colors = cx.theme();
        let theme = MermaidTheme {
            background: color_hex(colors.background),
            foreground: color_hex(colors.foreground),
            border: color_hex(colors.border),
            accent: color_hex(colors.accent),
            muted: color_hex(colors.muted_foreground),
        };
        let width = ((f32::from(window.viewport_size().width) * window.scale_factor()) as u32).max(1);
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        theme.hash(&mut hasher);
        width.hash(&mut hasher);
        let key = MermaidKey(hasher.finish());
        let view = window.current_view();
        let cache = cx.default_global::<DiagramCache>();
        if cache.waiting.len() >= MAX_ENTRIES && !cache.waiting.contains(&view) && !cache.entries.contains_key(&key) {
            return fallback(MermaidFailure::Busy);
        }
        let lookup = cache.lookup(key);
        match lookup {
            MermaidLookup::Ready(image) => {
                let preview = img(ImageSource::Render(Arc::clone(&image))).max_w_full();
                let Some(expand) = expand.clone() else {
                    return preview.into_any_element();
                };
                div()
                    .relative()
                    .child(preview)
                    .child(
                        div()
                            .absolute()
                            .top_1()
                            .right_1()
                            .bg(cx.theme().background)
                            .child(
                                Button::new(("mermaid-expand", offset))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Maximize)
                                    .tooltip(chat_labels::VIEW_FULL_SCREEN)
                                    .accessibility_label(chat_labels::VIEW_FULL_SCREEN)
                                    .on_click(move |_, _, cx| expand(Arc::clone(&image), cx)),
                            ),
                    )
                    .into_any_element()
            }
            MermaidLookup::Failed(reason) => fallback(reason),
            MermaidLookup::Pending { start } => {
                cache.waiting.insert(view);
                if start {
                    let source = source.to_owned();
                    cx.spawn(async move |cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                catch_unwind(AssertUnwindSafe(|| {
                                    rasterize_mermaid(&source, &theme, width, diagram_fonts())
                                }))
                                .unwrap_or(Err(MermaidFailure::Rasterization))
                            })
                            .await;
                        cx.update(|cx| {
                            let cache = cx.global_mut::<DiagramCache>();
                            cache.publish(key, result);
                            for view in std::mem::take(&mut cache.waiting) {
                                cx.notify(view);
                            }
                        });
                    })
                    .detach();
                }
                div().child(labels::MERMAID_PENDING).into_any_element()
            }
        }
    })
}

fn diagram_fonts() -> &'static Arc<Database> {
    static FONTS: OnceLock<Arc<Database>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut fonts = Database::new();
        for bytes in crate::application::theme::bundled_font_data() {
            fonts.load_font_data(bytes.to_vec());
        }
        Arc::new(fonts)
    })
}

#[expect(
    clippy::disallowed_types,
    reason = "Mermaid takes a caller-resolved theme role as hex text"
)]
fn color_hex(color: gpui::Hsla) -> String {
    let color = gpui::Rgba::from(color);
    let mut hex = String::from("#");
    for channel in [color.r, color.g, color.b] {
        let byte = (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        hex.push(char::from(DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    hex
}

fn has_author_configuration(source: &str) -> bool {
    let trimmed = source.trim_start_matches('\u{feff}').trim_start();
    source.contains("%%{")
        || trimmed
            .lines()
            .next()
            .is_some_and(|line| line.trim() == "---")
}

/// Host-resolved theme colours for Mermaid, as CSS hex strings.
#[derive(Clone, Hash, PartialEq, Eq)]
struct MermaidTheme {
    background: String,
    foreground: String,
    border: String,
    accent: String,
    muted: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MermaidFailure {
    Configuration,
    Parse,
    DiagramType,
    Construct,
    Bound,
    Svg,
    Rasterization,
    Oversize,
    Budget,
    Busy,
    SourceSize,
}

impl MermaidFailure {
    fn text(self) -> &'static str {
        match self {
            Self::Configuration => labels::MERMAID_CONFIGURATION_REJECTED,
            Self::Parse => labels::MERMAID_PARSE_ERROR,
            Self::DiagramType => labels::MERMAID_DIAGRAM_TYPE_REJECTED,
            Self::Construct => labels::MERMAID_CONSTRUCT_REJECTED,
            Self::Bound => labels::MERMAID_BOUND_EXCEEDED,
            Self::Svg => labels::MERMAID_SVG_REJECTED,
            Self::Rasterization => labels::MERMAID_RASTERIZATION_FAILED,
            Self::Oversize => labels::MERMAID_RASTER_OVERSIZE,
            Self::Budget => labels::MERMAID_RASTER_BUDGET_EXCEEDED,
            Self::Busy => labels::MERMAID_RENDER_BUSY,
            Self::SourceSize => labels::MERMAID_SOURCE_TOO_LARGE,
        }
    }
}

/// Runs every stage synchronously; called off the UI thread.
fn rasterize_mermaid(
    source: &str,
    theme: &MermaidTheme,
    target_width: u32,
    fonts: &Arc<Database>,
) -> Result<RenderImage, MermaidFailure> {
    if has_author_configuration(source) {
        return Err(MermaidFailure::Configuration);
    }
    let config = SourcePresentationConfig::from_value(serde_json::json!({
        "securityLevel": "strict",
        "htmlLabels": false,
        "flowchart": { "htmlLabels": false },
        "theme": "base",
        "fontFamily": TYPOGRAPHY_PAIRINGS[0].interface_family,
        "themeVariables": {
            "fontFamily": TYPOGRAPHY_PAIRINGS[0].interface_family,
            "fontSize": "13px",
            "background": theme.background,
            "primaryColor": theme.background,
            "primaryTextColor": theme.foreground,
            "primaryBorderColor": theme.border,
            "mainBkg": theme.background,
            "nodeBorder": theme.border,
            "nodeTextColor": theme.foreground,
            "lineColor": theme.muted,
            "textColor": theme.foreground,
            "secondaryColor": theme.accent,
            "tertiaryColor": theme.background,
            "edgeLabelBackground": theme.background
        }
    }));
    let engine = MermaidEngine::new().with_site_config(config);
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .map_err(|_| MermaidFailure::Parse)?
        .ok_or(MermaidFailure::Parse)?;
    vet_mermaid(&parsed)?;

    let svg = Renderer::new()
        .with_presentation_engine(engine)
        .render_svg_data(
            RenderRequest::svg(source, OperationControl::new(), SvgRequest::default())
                .with_parse_options(ParseOptions::strict()),
        )
        .map_err(|_| MermaidFailure::Svg)?
        .ok_or(MermaidFailure::Svg)?;
    screen_svg(&svg)?;

    let options = Options {
        resources_dir: None,
        ..Default::default()
    };
    let fonts = Arc::clone(fonts);
    let font = FontdbResolver::new(move || fonts);
    let resolvers = Resolvers {
        font: &font,
        image_href: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = Tree::from_str(&svg, &options, &resolvers).map_err(|_| MermaidFailure::Rasterization)?;
    let size = tree.size();
    let (width, height, scale) = raster_size(size.width(), size.height(), target_width)?;
    let mut pixmap = Pixmap::new(width, height).ok_or(MermaidFailure::Rasterization)?;
    render_svg(&tree, Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let mut data = pixmap.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        swap_rgba_pa_to_bgra(pixel);
    }
    let image = RgbaImage::from_raw(width, height, data).ok_or(MermaidFailure::Rasterization)?;
    Ok(RenderImage::new(smallvec![Frame::new(image)]))
}

fn vet_mermaid(parsed: &ParsedDiagramRender) -> Result<(), MermaidFailure> {
    if !matches!(
        parsed.metadata().diagram_type.as_str(),
        "flowchart" | "flowchart-v2" | "graph"
    ) {
        return Err(MermaidFailure::DiagramType);
    }
    let RenderSemanticModel::Flowchart(chart) = parsed.model() else {
        return Err(MermaidFailure::DiagramType);
    };
    if chart.nodes.len() > 256 || chart.edges.len() > 512 {
        return Err(MermaidFailure::Bound);
    }
    // Merman also records ordinary edge endpoints in vertex_calls; the list itself is not a callback flag.
    if !chart.class_defs.is_empty()
        || !chart.tooltips.is_empty()
        || chart.vertex_calls.iter().any(|value| value == "clickable")
        || chart.edge_defaults.as_ref().is_some_and(|defaults| {
            !defaults.style.is_empty()
                || defaults
                    .interpolate
                    .as_ref()
                    .is_some_and(|value| !value.is_empty())
        })
        || chart.nodes.iter().any(|node| {
            !node.styles.is_empty()
                || node.classes.iter().any(|value| value == "clickable")
                || node.link.as_ref().is_some_and(|value| !value.is_empty())
                || node
                    .link_target
                    .as_ref()
                    .is_some_and(|value| !value.is_empty())
                || node.img.as_ref().is_some_and(|value| !value.is_empty())
                || node.have_callback
        })
        || chart.edges.iter().any(|edge| {
            !edge.style.is_empty()
                || edge.classes.iter().any(|value| value == "clickable")
                || edge
                    .interpolate
                    .as_ref()
                    .is_some_and(|value| !value.is_empty())
        })
        || chart.subgraphs.iter().any(|subgraph| {
            !subgraph.styles.is_empty()
                || subgraph.classes.iter().any(|value| value == "clickable")
                || subgraph.nodes.iter().any(|value| value == "clickable")
                || subgraph
                    .metadata
                    .as_ref()
                    .is_some_and(has_forbidden_construct)
        })
    {
        return Err(MermaidFailure::Construct);
    }
    Ok(())
}

fn has_forbidden_construct(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            let forbidden = matches!(
                key.as_str(),
                "classDefs"
                    | "style"
                    | "styles"
                    | "linkStyle"
                    | "link"
                    | "linkTarget"
                    | "click"
                    | "callback"
                    | "haveCallback"
                    | "tooltip"
                    | "tooltips"
                    | "href"
                    | "image"
                    | "img"
                    | "url"
                    | "interpolate"
            );
            (forbidden && !empty_json(value)) || has_forbidden_construct(value)
        }),
        Value::Array(values) => {
            values.iter().any(has_forbidden_construct)
                || values
                    .iter()
                    .any(|value| value.as_str() == Some("clickable"))
        }
        _ => false,
    }
}

fn empty_json(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(value) => value.is_empty(),
        Value::Array(value) => value.is_empty(),
        Value::Object(value) => value.is_empty(),
        _ => false,
    }
}

fn screen_svg(svg: &str) -> Result<(), MermaidFailure> {
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: 100_000,
        ..Default::default()
    };
    let document = Document::parse_with_options(svg, options).map_err(|_| MermaidFailure::Svg)?;
    for node in document.descendants().filter(Node::is_element) {
        if matches!(node.tag_name().name(), "image" | "feImage" | "foreignObject")
            || node
                .attributes()
                .any(|attribute| attribute.name() == "href" && !attribute.value().starts_with('#'))
        {
            return Err(MermaidFailure::Svg);
        }
    }
    Ok(())
}

fn raster_size(width: f32, height: f32, target_width: u32) -> Result<(u32, u32, f32), MermaidFailure> {
    let width = f64::from(width);
    let height = f64::from(height);
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 || target_width == 0 {
        return Err(MermaidFailure::Oversize);
    }
    let mut scale = (f64::from(target_width) / width)
        .min(4096.0 / width)
        .min(4096.0 / height)
        .min((2_097_152.0 / (width * height)).sqrt());
    if (width * scale).round() < 1.0 || (height * scale).round() < 1.0 {
        return Err(MermaidFailure::Oversize);
    }
    let mut w = (width * scale).ceil() as u32;
    let mut h = (height * scale).ceil() as u32;
    if u64::from(w) * u64::from(h) > 2_097_152 {
        scale *= (2_097_152.0 / (u64::from(w) * u64::from(h)) as f64).sqrt() * 0.999;
        w = (width * scale).ceil() as u32;
        h = (height * scale).ceil() as u32;
    }
    if w == 0 || h == 0 {
        return Err(MermaidFailure::Oversize);
    }
    Ok((w, h, scale as f32))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use gpui::RenderImage;
    use image::{Frame, RgbaImage};
    use markdown::{ParseOptions, mdast::Node as AstNode, to_mdast};

    use super::{
        Database, DiagramCache, DiagramState, MAX_ENTRIES, MarkdownState, MermaidFailure, MermaidKey, MermaidLookup,
        MermaidTheme, RECENT_USE, diagram_state, has_author_configuration, has_closing_fence, raster_size,
        rasterize_mermaid, screen_svg,
    };
    use crate::application::theme::bundled_font_data;

    fn diagram_states(markdown: &str, state: MarkdownState) -> Vec<DiagramState> {
        fn collect(node: &AstNode, markdown: &str, state: MarkdownState, states: &mut Vec<DiagramState>) {
            if let AstNode::Code(code) = node
                && code.lang.as_deref() == Some("mermaid")
            {
                let position = code.position.as_ref().unwrap();
                let closed = has_closing_fence(&markdown[position.start.offset..position.end.offset], &code.value);
                states.push(diagram_state(closed, state));
            }
            if let Some(children) = node.children() {
                for child in children {
                    collect(child, markdown, state, states);
                }
            }
        }
        let ast = to_mdast(markdown, &ParseOptions::gfm()).unwrap();
        let mut states = Vec::new();
        collect(&ast, markdown, state, &mut states);
        states
    }

    #[test]
    fn incomplete_diagram_stays_pending_as_source_grows() {
        for source in [
            "```mermaid",
            "```mermaid\ngraph LR",
            "```mermaid\ngraph LR\nA-->",
            "```mermaid\ngraph LR\nA-->B\n\n",
            "```mermaid\ngraph LR\nA-->B\n``",
        ] {
            assert_eq!(
                diagram_states(source, MarkdownState::Streaming),
                [DiagramState::Pending]
            );
            assert_eq!(diagram_states(source, MarkdownState::Complete), [DiagramState::Source]);
        }
    }

    #[test]
    fn closed_diagrams_are_ready_even_while_the_reply_streams() {
        for source in [
            "```mermaid\ngraph LR\nA-->B\n```",
            "```mermaid\ngraph LR\nA-->B\n```\nmore text",
            "~~~mermaid\ngraph LR\nA-->B\n~~~~ \t",
            "````mermaid\ngraph LR\nA-->B\n`````",
            "```mermaid\r\ngraph LR\r\nA-->B\r\n```\r\n",
            "```mermaid\n```",
            "```mermaid\ngraph LR\n\n```",
            "   ```mermaid\n   graph LR\n   A-->B\n   ```",
            "> ```mermaid\n> graph LR\n> A-->B\n> ```",
            "- ```mermaid\n  graph LR\n  A-->B\n  ```",
        ] {
            assert_eq!(
                diagram_states(source, MarkdownState::Streaming),
                [DiagramState::Ready],
                "{source:?}"
            );
            assert_eq!(
                diagram_states(source, MarkdownState::Complete),
                [DiagramState::Ready],
                "{source:?}"
            );
        }
    }

    #[test]
    fn invalid_closers_remain_inert_source_when_the_reply_ends() {
        for source in [
            "```mermaid\ngraph LR\n~~~",
            "````mermaid\ngraph LR\n```",
            "```mermaid\ngraph LR\n``` trailing",
            "```mermaid\ngraph LR\n    ```",
            "```mermaid\ngraph LR\n~~~\n\n",
            "> ```mermaid\n> graph LR\n> ``",
        ] {
            assert_eq!(
                diagram_states(source, MarkdownState::Streaming),
                [DiagramState::Pending],
                "{source:?}"
            );
            assert_eq!(
                diagram_states(source, MarkdownState::Complete),
                [DiagramState::Source],
                "{source:?}"
            );
        }
    }

    #[test]
    fn fences_are_classified_independently_and_ordinary_code_is_untouched() {
        let source = "```rust\nlet x = 1;\n```\n\n```mermaid\ngraph LR\nA-->B\n```\n\n~~~mermaid\ngraph TD\nC-->";
        assert_eq!(
            diagram_states(source, MarkdownState::Streaming),
            [DiagramState::Ready, DiagramState::Pending],
        );
        assert_eq!(
            diagram_states(source, MarkdownState::Complete),
            [DiagramState::Ready, DiagramState::Source],
        );
    }

    fn theme() -> MermaidTheme {
        MermaidTheme {
            background: "#1a1b26".into(),
            foreground: "#ffffff".into(),
            border: "#414868".into(),
            accent: "#7aa2f7".into(),
            muted: "#565f89".into(),
        }
    }

    fn fonts() -> Arc<Database> {
        let mut fonts = Database::new();
        for bytes in bundled_font_data() {
            fonts.load_font_data(bytes.to_vec());
        }
        Arc::new(fonts)
    }

    #[test]
    fn rejects_non_flowcharts_and_author_constructs() {
        let fonts = fonts();
        for (source, expected) in [
            ("sequenceDiagram\nA->>B: hello", MermaidFailure::DiagramType),
            ("graph LR\nA-->B\nstyle A fill:red", MermaidFailure::Construct),
            ("graph LR\nA-->B\nclick A callback", MermaidFailure::Construct),
        ] {
            assert!(matches!(rasterize_mermaid(source, &theme(), 400, &fonts), Err(actual) if actual == expected));
        }
    }

    #[test]
    fn rejects_over_bound_nodes() {
        let mut source = String::from("graph LR\n");
        for index in 0..257 {
            source.push('N');
            source.push_str(&index.to_string());
            source.push('\n');
        }
        assert!(matches!(
            rasterize_mermaid(&source, &theme(), 400, &fonts()),
            Err(MermaidFailure::Bound)
        ));
    }

    #[test]
    fn screens_svg_resources() {
        assert!(screen_svg("<svg><image/></svg>").is_err());
        assert!(screen_svg("<svg><a href='https://example.org'/></svg>").is_err());
        assert!(screen_svg("<svg><a href='#local'/></svg>").is_ok());
    }

    #[test]
    fn raster_size_respects_bounds_and_aspect() {
        let (w, h, _) = raster_size(2000.0, 1000.0, 9000).unwrap();
        assert!(w <= 4096 && h <= 4096 && u64::from(w) * u64::from(h) <= 2_097_152);
        assert!((f64::from(w) / f64::from(h) - 2.0).abs() < 0.01);
        assert!(raster_size(1.0, 1.0, 0).is_err());
    }

    #[test]
    fn renders_simple_graph_with_bundled_fonts() {
        let image = rasterize_mermaid("graph LR\nA[Desktop] -->|Connect| B[Phone]", &theme(), 400, &fonts()).unwrap();
        assert!(
            image
                .as_bytes(0)
                .unwrap()
                .chunks_exact(4)
                .any(|pixel| { pixel[3] == 255 && pixel[..3].iter().all(|channel| *channel > 220) }),
            "the foreground-colored label glyphs must survive rasterization"
        );
    }

    #[test]
    fn preserves_theme_fill_in_bgra_order() {
        let image = rasterize_mermaid("graph LR\nA-->B", &theme(), 400, &fonts()).unwrap();
        let matching = image
            .as_bytes(0)
            .unwrap()
            .chunks_exact(4)
            .filter(|pixel| *pixel == [0x26, 0x1b, 0x1a, 0xff])
            .count();
        assert!(matching > 1, "the theme fill must survive beyond the first pixel");
    }

    #[test]
    fn renders_the_companion_architecture_flowchart() {
        let source = "flowchart LR\nPhone[Phone]\nChain[Personal chain]\nDesktop[Desktop]\n\
            Phone -->|Approve once| Chain\nChain -.->|Companion grant| Desktop\n\
            Phone <-->|Direct Aves connection| Desktop";
        rasterize_mermaid(source, &theme(), 1000, &fonts()).unwrap();
    }

    #[test]
    fn shares_one_render_slot_and_caches_failures() {
        let mut cache = DiagramCache::default();
        let first = MermaidKey(1);
        let second = MermaidKey(2);
        assert!(matches!(cache.lookup(first), MermaidLookup::Pending { start: true }));
        assert!(matches!(cache.lookup(second), MermaidLookup::Pending { start: false }));
        cache.publish(first, Err(MermaidFailure::Parse));
        assert!(matches!(
            cache.lookup(first),
            MermaidLookup::Failed(MermaidFailure::Parse)
        ));
        assert!(matches!(cache.lookup(second), MermaidLookup::Pending { start: true }));
    }

    #[test]
    fn cache_preserves_recent_diagrams_until_an_older_entry_can_be_evicted() {
        let mut cache = DiagramCache::default();
        for index in 0..MAX_ENTRIES {
            let key = MermaidKey(index as u64);
            assert!(matches!(cache.lookup(key), MermaidLookup::Pending { start: true }));
            let image = RenderImage::new(vec![Frame::new(RgbaImage::new(1, 1))]);
            cache.publish(key, Ok(image));
        }
        let new = MermaidKey(MAX_ENTRIES as u64);
        assert!(matches!(
            cache.lookup(new),
            MermaidLookup::Failed(MermaidFailure::Budget)
        ));
        cache.entries.get_mut(&MermaidKey(0)).unwrap().last_use = Instant::now() - RECENT_USE;
        assert!(matches!(cache.lookup(new), MermaidLookup::Pending { start: true }));
        assert!(!cache.entries.contains_key(&MermaidKey(0)));
    }

    #[test]
    fn cached_parse_failures_do_not_block_new_diagrams() {
        let mut cache = DiagramCache::default();
        for index in 0..MAX_ENTRIES {
            let key = MermaidKey(index as u64);
            assert!(matches!(cache.lookup(key), MermaidLookup::Pending { start: true }));
            cache.publish(key, Err(MermaidFailure::Parse));
        }
        assert!(matches!(
            cache.lookup(MermaidKey(MAX_ENTRIES as u64)),
            MermaidLookup::Pending { start: true }
        ));
    }

    #[test]
    fn cached_pressure_fallback_expires() {
        let mut cache = DiagramCache::default();
        let key = MermaidKey(1);
        cache.publish(key, Err(MermaidFailure::Budget));
        assert!(matches!(
            cache.lookup(key),
            MermaidLookup::Failed(MermaidFailure::Budget)
        ));
        cache.entries.get_mut(&key).unwrap().last_use = Instant::now() - RECENT_USE;
        assert!(matches!(cache.lookup(key), MermaidLookup::Pending { start: true }));
    }

    #[test]
    fn rejects_author_configuration_before_parsing() {
        assert!(has_author_configuration("%%{init: {}}%%\ngraph TD\nA-->B"));
        assert!(has_author_configuration(
            "\u{feff}  \n---\ntitle: sample\n---\ngraph TD\nA-->B"
        ));
        assert!(!has_author_configuration("graph TD\nA[hello] --> B[world]"));
    }
}
