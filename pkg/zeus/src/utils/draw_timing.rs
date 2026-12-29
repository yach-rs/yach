//! Dev-only draw timing: names the part of a view that is slow to build or draw. The lag journal gives one
//! number per view; these split it. Nothing is measured or logged outside the `profiler` feature.

#[cfg(feature = "profiler")]
use std::panic::Location;
#[cfg(feature = "profiler")]
use std::time::{Duration, Instant};

use gpui::{AnyElement, IntoElement};
#[cfg(feature = "profiler")]
use gpui::{App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels, Window};

/// A part is logged only from this length, per frame.
#[cfg(feature = "profiler")]
const SLOW: Duration = Duration::from_millis(50);

/// Times the steps of one `render` call; `mark` closes the step that just ran.
pub(crate) struct RenderSections {
    #[cfg(feature = "profiler")]
    view: &'static str,
    #[cfg(feature = "profiler")]
    last: Instant,
}

impl RenderSections {
    #[cfg_attr(
        not(feature = "profiler"),
        expect(unused_variables, reason = "the view is named only in dev logs")
    )]
    pub(crate) fn start(view: &'static str) -> Self {
        Self {
            #[cfg(feature = "profiler")]
            view,
            #[cfg(feature = "profiler")]
            last: Instant::now(),
        }
    }

    #[cfg_attr(
        not(feature = "profiler"),
        expect(
            unused_variables,
            clippy::unused_self,
            reason = "sections are timed only in dev builds"
        )
    )]
    pub(crate) fn mark(&mut self, section: &'static str) {
        #[cfg(feature = "profiler")]
        {
            let elapsed = self.last.elapsed();
            if elapsed >= SLOW {
                tracing::info!(
                    target: "yach::lag",
                    view = self.view,
                    section,
                    ms = elapsed.as_millis(),
                    "slow render section"
                );
            }
            self.last = Instant::now();
        }
    }
}

/// Wraps a part of a view so its layout, prepaint and paint are timed together, child views included.
#[cfg_attr(
    not(feature = "profiler"),
    expect(unused_variables, reason = "the part is named only in dev logs")
)]
pub(crate) fn timed(section: &'static str, element: impl IntoElement) -> AnyElement {
    #[cfg(feature = "profiler")]
    {
        Timed {
            section,
            element: element.into_any_element(),
            phases: [Duration::ZERO; 2],
        }
        .into_any_element()
    }
    #[cfg(not(feature = "profiler"))]
    element.into_any_element()
}

#[cfg(feature = "profiler")]
struct Timed {
    section: &'static str,
    element: AnyElement,
    /// Layout, then prepaint; paint closes the frame.
    phases: [Duration; 2],
}

#[cfg(feature = "profiler")]
impl Element for Timed {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let started = Instant::now();
        let layout = self.element.request_layout(window, cx);
        self.phases[0] = started.elapsed();
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let started = Instant::now();
        self.element.prepaint(window, cx);
        self.phases[1] = started.elapsed();
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let started = Instant::now();
        self.element.paint(window, cx);
        let paint = started.elapsed();
        let [layout, prepaint] = self.phases;
        if layout + prepaint + paint >= SLOW {
            tracing::info!(
                target: "yach::lag",
                section = self.section,
                layout_ms = layout.as_millis(),
                prepaint_ms = prepaint.as_millis(),
                paint_ms = paint.as_millis(),
                "slow draw section"
            );
        }
    }
}
