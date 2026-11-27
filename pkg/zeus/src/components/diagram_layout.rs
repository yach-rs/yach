//! Shared layered diagram placement and edge routing.

use std::collections::HashSet;

use layout::core::base::Orientation;
use layout::core::format::{ClipHandle, RenderBackend};
use layout::core::geometry::{Point as LayoutPoint, Position};
use layout::core::style::StyleAttr;
use layout::std_shapes::shapes::{Arrow, Element, LineEndKind, ShapeKind};
use layout::topo::layout::VisualGraph;

/// A node's dimensions and clear space on each side, in pixels.
#[derive(Clone, Copy)]
pub(crate) struct NodeSize {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) halo_x: f32,
    pub(crate) halo_y: f32,
}

/// Node positions in input order and routed edges, normalized to a top-left origin.
pub(crate) struct Placement {
    pub(crate) cards: Vec<Option<(f32, f32)>>,
    pub(crate) edges: Vec<PlacedEdge>,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

/// A directed edge and the intermediate points of its route.
pub(crate) struct PlacedEdge {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) via: Vec<(f32, f32)>,
}

/// Collects the routed edges layout-rs plays back; cards are drawn by GPUI, so the rest is ignored.
#[derive(Default)]
struct EdgeRecorder {
    edges: Vec<Vec<(LayoutPoint, LayoutPoint)>>,
}

impl RenderBackend for EdgeRecorder {
    fn draw_rect(&mut self, _: LayoutPoint, _: LayoutPoint, _: &StyleAttr, _: Option<String>, _: Option<ClipHandle>) {}
    fn draw_line(&mut self, _: LayoutPoint, _: LayoutPoint, _: &StyleAttr, _: Option<String>) {}
    fn draw_circle(&mut self, _: LayoutPoint, _: LayoutPoint, _: &StyleAttr, _: Option<String>) {}
    fn draw_text(&mut self, _: LayoutPoint, _: &str, _: &StyleAttr) {}
    fn draw_arrow(
        &mut self,
        path: &[(LayoutPoint, LayoutPoint)],
        _: bool,
        _: (bool, bool),
        _: &StyleAttr,
        _: Option<String>,
        _: &str,
    ) {
        if path.len() >= 2 {
            self.edges.push(path.to_vec());
        }
    }
    fn create_clip(&mut self, _: LayoutPoint, _: LayoutPoint, _: usize) -> ClipHandle {
        0
    }
}

/// Place every node, including isolated nodes; edge pairs index the input nodes.
pub(crate) fn place(sizes: &[NodeSize], edges: &[(usize, usize)], vertical: bool) -> Placement {
    let orientation = if vertical {
        Orientation::TopToBottom
    } else {
        Orientation::LeftToRight
    };
    let mut graph = VisualGraph::new(orientation);
    let handles: Vec<_> = sizes
        .iter()
        .map(|node| {
            let size = LayoutPoint::new(f64::from(node.width), f64::from(node.height));
            let halo = LayoutPoint::new(f64::from(node.halo_x), f64::from(node.halo_y));
            let mut element = Element::create(ShapeKind::new_box(""), StyleAttr::simple(), orientation, size);
            element.pos = Position::new(LayoutPoint::zero(), size, LayoutPoint::zero(), halo);
            Some(graph.add_node(element))
        })
        .collect();
    for &(from, to) in edges {
        if let (Some(Some(from)), Some(Some(to))) = (handles.get(from), handles.get(to)) {
            let arrow = Arrow {
                end: LineEndKind::None,
                ..Arrow::default()
            };
            graph.add_edge(arrow, *from, *to);
        }
    }
    let mut recorder = EdgeRecorder::default();
    if graph.num_nodes() > 0 {
        graph.do_it(false, false, false, &mut recorder);
    }
    let boxes: Vec<_> = handles
        .iter()
        .map(|handle| handle.map(|handle| graph.pos(handle).bbox(false)))
        .collect();
    // Shift everything so the drawing starts at the origin.
    let points = boxes
        .iter()
        .flatten()
        .flat_map(|(top_left, bottom_right)| [*top_left, *bottom_right])
        .chain(recorder.edges.iter().flatten().flat_map(|(a, b)| [*a, *b]));
    let (mut min, mut max) = (LayoutPoint::splat(f64::MAX), LayoutPoint::splat(f64::MIN));
    for point in points {
        min = LayoutPoint::new(min.x.min(point.x), min.y.min(point.y));
        max = LayoutPoint::new(max.x.max(point.x), max.y.max(point.y));
    }
    if min.x > max.x {
        return Placement {
            cards: vec![None; sizes.len()],
            edges: Vec::new(),
            width: 0.0,
            height: 0.0,
        };
    }
    let shift = |point: LayoutPoint| ((point.x - min.x) as f32, (point.y - min.y) as f32);
    // Each recorded curve is matched back to its two cards by its ends; only its middle points are kept, as
    // the ends are redrawn at the cards' ports.
    let nearest = |point: LayoutPoint| {
        boxes
            .iter()
            .enumerate()
            .filter_map(|(index, card)| {
                card.map(|(top_left, bottom_right)| {
                    let dx = (top_left.x - point.x)
                        .max(point.x - bottom_right.x)
                        .max(0.0);
                    let dy = (top_left.y - point.y)
                        .max(point.y - bottom_right.y)
                        .max(0.0);
                    (index, dx * dx + dy * dy)
                })
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    };
    let depends: HashSet<_> = edges.iter().copied().collect();
    let edges = recorder
        .edges
        .into_iter()
        .filter_map(|path| {
            let anchors: Vec<_> = std::iter::once(path[0].0)
                .chain(path.iter().skip(1).map(|pair| pair.1))
                .collect();
            let (mut from, mut to) = (nearest(*anchors.first()?)?, nearest(*anchors.last()?)?);
            let mut via: Vec<_> = anchors[1..anchors.len() - 1]
                .iter()
                .map(|point| shift(*point))
                .collect();
            // A cycle's edge may come back reversed; keep the dependency's direction.
            if !depends.contains(&(from, to)) && depends.contains(&(to, from)) {
                (from, to) = (to, from);
                via.reverse();
            }
            (from != to).then_some(PlacedEdge { from, to, via })
        })
        .collect();
    Placement {
        cards: boxes
            .iter()
            .map(|card| card.map(|(top_left, _)| shift(top_left)))
            .collect(),
        edges,
        width: (max.x - min.x) as f32,
        height: (max.y - min.y) as f32,
    }
}
