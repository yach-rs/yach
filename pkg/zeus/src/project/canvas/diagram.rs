use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Canvas, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, PathBuilder,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px, relative, rems,
};
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use hades::project::canvas::{DiagramEdge, DiagramNode, DrawingElement, GraphDirection};

use super::{
    blocks::{self, RenderState},
    render::{CanvasEvent, CanvasView},
};
use crate::components::diagram_layout::{self, NodeSize, Placement};
use crate::labels::canvas as labels;

const NODE_WIDTH: f32 = 224.0;
const NODE_HEIGHT: f32 = 76.0;

enum CoverageFailure {
    Node(usize),
    Edge(usize),
    PlacedEdge(usize, usize),
}

fn coverage(placement: &Placement, count: usize, edges: &[(usize, usize)]) -> Result<(), CoverageFailure> {
    if placement.cards.len() != count {
        return Err(CoverageFailure::Node(placement.cards.len().min(count)));
    }
    for index in 0..count {
        if placement.cards.get(index).and_then(|card| *card).is_none() {
            return Err(CoverageFailure::Node(index));
        }
    }
    let mut seen = HashSet::new();
    for edge in &placement.edges {
        if edge.from >= count || edge.to >= count || !seen.insert((edge.from, edge.to)) {
            return Err(CoverageFailure::PlacedEdge(edge.from, edge.to));
        }
    }
    for (index, edge) in edges.iter().enumerate() {
        if !seen.contains(edge) {
            return Err(CoverageFailure::Edge(index));
        }
    }
    Ok(())
}

pub(super) fn render_graph(
    direction: GraphDirection,
    nodes: Vec<DiagramNode>,
    edges: Vec<DiagramEdge>,
    path: String,
    state: &RenderState<'_>,
    window: &mut Window,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let vertical = direction == GraphDirection::TopToBottom;
    let (halo_x, halo_y) = if vertical { (12.0, 36.0) } else { (36.0, 12.0) };
    let text_style = window.text_style();
    let font_size = text_style.font_size.to_pixels(window.rem_size());
    let line_height = window.pixel_snap(
        text_style
            .line_height
            .to_pixels(font_size.into(), window.rem_size()),
    );
    let padding = rems(0.75).to_pixels(window.rem_size());
    let inset = padding + px(1.0);
    let mut sizes = Vec::with_capacity(nodes.len());
    for node in &nodes {
        let lines = match window.text_system().shape_text(
            node.label.clone().into(),
            font_size,
            &[text_style.to_run(node.label.len())],
            Some(px(NODE_WIDTH) - inset * 2.0),
            None,
        ) {
            Ok(lines) => lines,
            Err(_) => {
                return div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::graph_node_placement(&path, &node.id))
                    .into_any_element();
            }
        };
        let text_height: f32 = lines
            .iter()
            .map(|line| f32::from(line.size(line_height).height))
            .sum();
        sizes.push(NodeSize {
            width: NODE_WIDTH,
            height: NODE_HEIGHT.max(text_height + f32::from(inset * 2.0)),
            halo_x,
            halo_y,
        });
    }
    let indices: HashMap<_, _> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();
    let mut pairs = Vec::with_capacity(edges.len());
    for edge in &edges {
        match (indices.get(edge.from.as_str()), indices.get(edge.to.as_str())) {
            (Some(&from), Some(&to)) => pairs.push((from, to)),
            _ => {
                return div()
                    .child(labels::graph_uncovered_edge(&path, &edge.from, &edge.to))
                    .into_any_element();
            }
        }
    }
    let placement = diagram_layout::place(&sizes, &pairs, vertical);
    if let Err(failure) = coverage(&placement, nodes.len(), &pairs) {
        let message = match failure {
            CoverageFailure::Node(index) => {
                let name = nodes
                    .get(index)
                    .map_or_else(|| index.to_string(), |node| node.id.clone());
                labels::graph_node_placement(&path, &name)
            }
            CoverageFailure::Edge(index) => labels::graph_uncovered_edge(&path, &edges[index].from, &edges[index].to),
            CoverageFailure::PlacedEdge(from, to) => {
                let from = nodes
                    .get(from)
                    .map_or_else(|| from.to_string(), |node| node.id.clone());
                let to = nodes
                    .get(to)
                    .map_or_else(|| to.to_string(), |node| node.id.clone());
                labels::graph_uncovered_edge(&path, &from, &to)
            }
        };
        return div()
            .text_color(cx.theme().muted_foreground)
            .child(message)
            .into_any_element();
    }
    let border = cx.theme().border;
    let background = cx.theme().background;
    let muted = cx.theme().muted_foreground;
    let mut graph = div()
        .relative()
        .flex_shrink_0()
        .w(px(placement.width))
        .h(px(placement.height))
        .child(
            edge_paths(&placement, &sizes, vertical)
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        );
    for (index, node) in nodes.into_iter().enumerate() {
        let Some((x, y)) = placement.cards[index] else { continue };
        let resolution = node
            .command
            .as_ref()
            .map(|call| blocks::resolve_command(call, *state.workspace, state.context, state.read_only));
        let reason = resolution
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .copied();
        let mut card = div()
            .id(["canvas-graph-", &path, "-", &index.to_string()].concat())
            .w(px(NODE_WIDTH))
            .h(px(sizes[index].height))
            .p(rems(0.75))
            .flex()
            .items_center()
            .border_1()
            .border_color(border)
            .rounded(px(4.0))
            .bg(background)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .child(node.label),
            );
        if let Some(reason) = reason {
            card = card
                .text_color(muted)
                .tooltip(move |window, cx| Tooltip::new(reason).build(window, cx));
        }
        if let Some(Ok((id, context))) = resolution {
            card = card
                .cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(CanvasEvent::ExecuteCommand(id, context.clone()));
                }));
        }
        graph = graph.child(div().absolute().left(px(x)).top(px(y)).child(card));
    }
    div()
        .id(["canvas-graph-scroll-", &path].concat())
        .min_w_0()
        .overflow_x_scroll()
        .child(graph)
        .into_any_element()
}

fn edge_paths(placement: &Placement, sizes: &[NodeSize], vertical: bool) -> Canvas<()> {
    let port = |index: usize, outgoing: bool| {
        let (x, y) = placement.cards[index].unwrap_or_default();
        let size = sizes[index];
        match (vertical, outgoing) {
            (false, true) => (x + size.width, y + size.height / 2.0),
            (false, false) => (x, y + size.height / 2.0),
            (true, true) => (x + size.width / 2.0, y + size.height),
            (true, false) => (x + size.width / 2.0, y),
        }
    };
    let routes: Vec<Vec<_>> = placement
        .edges
        .iter()
        .map(|edge| {
            std::iter::once(port(edge.from, true))
                .chain(edge.via.iter().copied())
                .chain(std::iter::once(port(edge.to, false)))
                .collect()
        })
        .collect();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let at = |(x, y)| bounds.origin + point(px(x), px(y));
            let mut path = PathBuilder::stroke(px(1.0));
            for points in &routes {
                path.move_to(at(points[0]));
                for pair in points.windows(2) {
                    let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
                    let (a, b) = if vertical {
                        let bend = (by - ay) / 2.0;
                        ((ax, ay + bend), (bx, by - bend))
                    } else {
                        let bend = (bx - ax) / 2.0;
                        ((ax + bend, ay), (bx - bend, by))
                    };
                    path.cubic_bezier_to(at(pair[1]), at(a), at(b));
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, cx.theme().border);
            }
        },
    )
}

fn fraction(value: f64, dimension: f64) -> f32 {
    (value / dimension) as f32
}

pub(super) fn render_drawing(
    width: f64,
    height: f64,
    elements: Vec<DrawingElement>,
    _path: String,
    _state: &RenderState<'_>,
    _window: &mut Window,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let theme = cx.theme();
    let mut layer = div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .overflow_hidden();
    for element in elements {
        match element {
            DrawingElement::Text { x, y, text } => {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(relative(fraction(x, width)))
                        .top(relative(fraction(y, height)))
                        .text_color(theme.foreground)
                        .child(text),
                );
            }
            DrawingElement::Box {
                x,
                y,
                width: w,
                height: h,
            } => {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(relative(fraction(x.min(x + w), width)))
                        .top(relative(fraction(y.min(y + h), height)))
                        .w(relative(fraction(w.abs(), width)))
                        .h(relative(fraction(h.abs(), height)))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary),
                );
            }
            DrawingElement::Circle { x, y, radius } => {
                let r = radius.abs();
                layer = layer.child(
                    div()
                        .absolute()
                        .left(relative(fraction(x - r, width)))
                        .top(relative(fraction(y - r, height)))
                        .w(relative(fraction(2.0 * r, width)))
                        .h(relative(fraction(2.0 * r, height)))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary),
                );
            }
            DrawingElement::Line { x1, y1, x2, y2 } => {
                layer = layer.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            let at = |x, y| {
                                bounds.origin
                                    + point(
                                        px(f32::from(bounds.size.width) * fraction(x, width)),
                                        px(f32::from(bounds.size.height) * fraction(y, height)),
                                    )
                            };
                            let mut path = PathBuilder::stroke(px(1.0));
                            path.move_to(at(x1, y1));
                            path.line_to(at(x2, y2));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, cx.theme().foreground);
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                );
            }
        }
    }
    div()
        .relative()
        .w_full()
        .pt(relative(fraction(height, width)))
        .child(layer)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::diagram_layout::PlacedEdge;

    #[test]
    fn coverage_requires_every_card_and_edge() {
        let mut placement = Placement {
            cards: vec![Some((0.0, 0.0)), None],
            edges: vec![],
            width: 0.0,
            height: 0.0,
        };
        assert!(matches!(
            coverage(&placement, 2, &[(0, 1)]),
            Err(CoverageFailure::Node(1))
        ));
        placement.cards[1] = Some((1.0, 0.0));
        assert!(matches!(
            coverage(&placement, 2, &[(0, 1)]),
            Err(CoverageFailure::Edge(0))
        ));
        placement.edges.push(PlacedEdge {
            from: 0,
            to: 1,
            via: vec![],
        });
        assert!(coverage(&placement, 2, &[(0, 1)]).is_ok());
        placement.cards.push(Some((2.0, 0.0)));
        assert!(matches!(
            coverage(&placement, 2, &[(0, 1)]),
            Err(CoverageFailure::Node(2))
        ));
        placement.cards.pop();
        placement.edges.push(PlacedEdge {
            from: 0,
            to: 1,
            via: vec![],
        });
        assert!(matches!(
            coverage(&placement, 2, &[(0, 1)]),
            Err(CoverageFailure::PlacedEdge(0, 1))
        ));
        placement.edges.pop();
        placement.edges.push(PlacedEdge {
            from: 2,
            to: 1,
            via: vec![],
        });
        assert!(matches!(
            coverage(&placement, 2, &[]),
            Err(CoverageFailure::PlacedEdge(2, 1))
        ));
    }

    #[test]
    fn drawing_coordinates_scale_against_declared_dimensions() {
        assert_eq!(fraction(50.0, 200.0), 0.25);
        assert_eq!(fraction(-10.0, 100.0), -0.1);
        assert_eq!(fraction(150.0, 100.0), 1.5);
    }
}
