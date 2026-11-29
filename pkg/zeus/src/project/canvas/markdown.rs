use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, PoisonError},
};

use gpui::{
    AnyElement, Context, ImageSource, IntoElement as _, ParentElement as _, RenderImage, Styled as _, Window, div, img,
    swap_rgba_pa_to_bgra,
};
use gpui_kit::base::text::TextView;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::{MarkdownNode, markdown_ast};
use image::{Frame, RgbaImage};
use merman::{
    MermaidEngine, OperationControl, ParseOptions, ParsedDiagramRender, RenderRequest, Renderer,
    SourcePresentationConfig, SvgRequest, model::presentation::RenderSemanticModel,
};
use resvg::{
    render as render_svg,
    tiny_skia::{Pixmap, Transform},
    usvg::{ImageHrefResolver, Options, Tree, fontdb::Database},
};
use roxmltree::{Document, Node, ParsingOptions};
use serde_json::Value;
use smallvec::smallvec;

use crate::labels::canvas as labels;

use super::{
    blocks::RenderState,
    render::{CanvasView, MermaidKey, MermaidLookup},
};

pub(super) fn render_markdown(
    text: String,
    path: String,
    state: &RenderState<'_>,
    window: &mut Window,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let id = ["canvas-markdown-", &path].concat();
    let colors = cx.theme();
    let theme = MermaidTheme {
        background: color_hex(colors.background),
        foreground: color_hex(colors.foreground),
        border: color_hex(colors.border),
        accent: color_hex(colors.accent),
        muted: color_hex(colors.muted_foreground),
    };
    let width = (f32::from(window.viewport_size().width) * window.scale_factor()) as u32;
    let width = width.max(1);
    let weak = cx.weak_entity();
    let cache = state.mermaid.clone();
    // The shared styling, keeping the canvas's own rules: links are text and images are inert.
    let view = TextView::markdown(id, text)
        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
        .link(|_, _| None)
        .markdown_block_parser(|node, context| {
            let markdown_ast::Node::Code(code) = node else {
                return None;
            };
            if code.lang.as_deref() != Some("mermaid") {
                return None;
            }
            Some(
                MarkdownNode::new("canvas-mermaid", ())
                    .text(code.value.clone())
                    .markdown(context.node_source(node)?.to_owned()),
            )
        })
        .markdown_block_renderer("canvas-mermaid", move |node, _, cx| {
            let source = node.as_text();
            if has_author_configuration(source) {
                return div()
                    .child(labels::mermaid_configuration_rejected(&path))
                    .into_any_element();
            }
            let mut hasher = DefaultHasher::new();
            source.hash(&mut hasher);
            theme.hash(&mut hasher);
            width.hash(&mut hasher);
            let key = MermaidKey(hasher.finish());
            let lookup = cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .lookup(key, &path);
            match lookup {
                MermaidLookup::Ready(image) => img(ImageSource::Render(image))
                    .max_w_full()
                    .into_any_element(),
                MermaidLookup::Failed(text) => div().child(text).into_any_element(),
                MermaidLookup::Pending { start } => {
                    if let Some(work) = start {
                        let fonts = cache.lock().unwrap_or_else(PoisonError::into_inner).fonts();
                        let source = source.to_owned();
                        let theme = theme.clone();
                        let path = path.clone();
                        let weak = weak.clone();
                        cx.spawn(async move |cx| {
                            let result = cx
                                .background_executor()
                                .spawn(async move { rasterize_mermaid(&source, &theme, width, &fonts) })
                                .await;
                            let _ = weak.update(cx, |view, cx| {
                                view.mermaid
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .publish(
                                        key,
                                        work,
                                        result
                                            .map(Arc::new)
                                            .map_err(|failure| failure.text(&path).into()),
                                        &path,
                                    );
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    div().child(labels::MERMAID_PENDING).into_any_element()
                }
            }
        });
    crate::components::markdown::styled(view, None)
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
pub(super) struct MermaidTheme {
    pub(super) background: String,
    pub(super) foreground: String,
    pub(super) border: String,
    pub(super) accent: String,
    pub(super) muted: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MermaidFailure {
    Configuration,
    Parse,
    DiagramType,
    Construct,
    Bound,
    Svg,
    Rasterization,
    Oversize,
}

impl MermaidFailure {
    /// Display text naming the block path.
    pub(super) fn text(&self, path: &str) -> String {
        match self {
            Self::Configuration => labels::mermaid_configuration_rejected(path),
            Self::Parse => labels::mermaid_parse_error(path),
            Self::DiagramType => labels::mermaid_diagram_type_rejected(path),
            Self::Construct => labels::mermaid_construct_rejected(path),
            Self::Bound => labels::mermaid_bound_exceeded(path),
            Self::Svg => labels::mermaid_svg_rejected(path),
            Self::Rasterization => labels::mermaid_rasterization_failed(path),
            Self::Oversize => labels::mermaid_raster_oversize(path),
        }
    }
}

/// Runs every stage synchronously; called off the UI thread.
pub(super) fn rasterize_mermaid(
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
        "themeVariables": {
            "background": theme.background,
            "primaryColor": theme.background,
            "primaryTextColor": theme.foreground,
            "primaryBorderColor": theme.border,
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
        fontdb: Arc::clone(fonts),
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = Tree::from_str(&svg, &options).map_err(|_| MermaidFailure::Rasterization)?;
    let size = tree.size();
    let (width, height, scale) = raster_size(size.width(), size.height(), target_width)?;
    let mut pixmap = Pixmap::new(width, height).ok_or(MermaidFailure::Rasterization)?;
    render_svg(&tree, Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let mut data = pixmap.take();
    swap_rgba_pa_to_bgra(&mut data);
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

    use super::{
        Database, MermaidFailure, MermaidTheme, has_author_configuration, raster_size, rasterize_mermaid, screen_svg,
    };
    use crate::application::theme::bundled_font_data;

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
        rasterize_mermaid("graph LR\nA-->B", &theme(), 400, &fonts()).unwrap();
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
