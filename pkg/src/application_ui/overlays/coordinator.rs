//! Shell overlay coordination and serialized shell-state persistence.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ElementId, IntoElement, ParentElement as _, Styled as _,
    WeakFocusHandle, Window, div, px,
};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};

use aves::config::{SaveConfigSectionInput, dispatch_save_config_section};

use crate::application_runtime::ShellStateSettings;
use crate::backend::YachBackend;

const SHELL_STATE_SECTION: &str = "shell_state";

pub(crate) const OVERLAY_TRANSITION_DURATION: Duration = Duration::from_millis(220);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Overlay {
    /// The first-launch and user-invoked Settings surface.
    ApplicationSettings,
    /// The native action search surface.
    CommandPalette,
    /// The action-reference surface.
    KeyboardShortcuts,
    /// The bird-triggered application menu.
    TopbarMenu,
    /// The selected fixed delivery ticket's retained summary surface.
    TicketFlyover,
}

impl Overlay {
    fn animates_lifecycle(self) -> bool {
        !matches!(self, Self::TopbarMenu)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TransitionPhase {
    Entering,
    Exiting,
}

#[derive(Default)]
pub(crate) struct OverlayCoordinator {
    current: Option<Overlay>,
    pending: Option<Overlay>,
    phase: Option<TransitionPhase>,
    generation: u64,
    return_focus: Option<WeakFocusHandle>,
    focus_restore_pending: bool,
}

impl OverlayCoordinator {
    pub(crate) fn open_initial(&mut self, initial: Overlay, focused: Option<WeakFocusHandle>) {
        if self.return_focus.is_none() {
            self.return_focus = focused;
        }
        self.current = Some(initial);
        self.phase = initial
            .animates_lifecycle()
            .then_some(TransitionPhase::Entering);
        self.generation = self.generation.wrapping_add(1);
    }

    pub(crate) fn current(&self) -> Option<Overlay> {
        self.current
    }

    pub(crate) fn has_overlay(&self) -> bool {
        self.current.is_some() || self.pending.is_some()
    }

    pub(crate) fn proximity_reveals_allowed(&self) -> bool {
        !self.has_overlay()
    }

    pub(crate) fn transitioning(&self) -> bool {
        self.phase.is_some()
    }

    pub(crate) fn phase(&self) -> Option<TransitionPhase> {
        self.phase
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Keeps an outgoing surface mounted for its exit before showing the requested one.
    pub(crate) fn open(&mut self, next: Overlay, window: &Window, cx: &App) {
        self.open_with_focus(next, window.focused(cx).map(|focus| focus.downgrade()));
    }

    pub(crate) fn open_unfocused(&mut self, next: Overlay) {
        self.open_with_focus(next, None);
    }

    fn open_with_focus(&mut self, next: Overlay, focused: Option<WeakFocusHandle>) {
        if self.current == Some(next) && self.pending.is_none() || self.pending == Some(next) {
            return;
        }
        if self.current.is_some() {
            if !self.current.is_some_and(Overlay::animates_lifecycle) || !next.animates_lifecycle() {
                self.current = Some(next);
                self.pending = None;
                self.phase = next
                    .animates_lifecycle()
                    .then_some(TransitionPhase::Entering);
                self.generation = self.generation.wrapping_add(1);
                return;
            }
            self.pending = Some(next);
            if self.phase != Some(TransitionPhase::Exiting) {
                self.phase = Some(TransitionPhase::Exiting);
                self.generation = self.generation.wrapping_add(1);
            }
            return;
        }
        if self.return_focus.is_none() {
            self.return_focus = focused;
        }
        self.current = Some(next);
        self.phase = next
            .animates_lifecycle()
            .then_some(TransitionPhase::Entering);
        self.generation = self.generation.wrapping_add(1);
    }

    /// Advances a finished transition and returns whether another animation starts.
    pub(crate) fn complete_transition(&mut self) -> bool {
        let phase = self.phase.take();
        match phase {
            Some(TransitionPhase::Entering) => false,
            Some(TransitionPhase::Exiting) => {
                if let Some(next) = self.pending.take() {
                    self.current = Some(next);
                    self.phase = next
                        .animates_lifecycle()
                        .then_some(TransitionPhase::Entering);
                    self.generation = self.generation.wrapping_add(1);
                    self.phase.is_some()
                } else {
                    self.current = None;
                    self.focus_restore_pending = true;
                    false
                }
            }
            None => false,
        }
    }

    pub(crate) fn dismiss(&mut self) {
        if self.current.is_some() {
            self.pending = None;
            if !self.current.is_some_and(Overlay::animates_lifecycle) {
                self.current = None;
                self.phase = None;
                self.focus_restore_pending = true;
                self.generation = self.generation.wrapping_add(1);
                return;
            }
            if self.phase != Some(TransitionPhase::Exiting) {
                self.phase = Some(TransitionPhase::Exiting);
                self.generation = self.generation.wrapping_add(1);
            }
        } else {
            self.phase = None;
            self.pending = None;
            self.focus_restore_pending = true;
        }
    }

    pub(crate) fn restore_focus(&mut self, window: &mut Window, cx: &mut App) {
        if !self.focus_restore_pending {
            return;
        }
        self.focus_restore_pending = false;
        if let Some(focus) = self.return_focus.take().and_then(|focus| focus.upgrade()) {
            window.focus(&focus, cx);
        }
    }

    pub(crate) fn toggle(&mut self, overlay: Overlay, window: &Window, cx: &App) {
        self.toggle_with_focus(overlay, window.focused(cx).map(|focus| focus.downgrade()));
    }

    fn toggle_with_focus(&mut self, overlay: Overlay, focused: Option<WeakFocusHandle>) {
        if self.current == Some(overlay) || self.pending == Some(overlay) {
            self.dismiss();
        } else {
            self.open_with_focus(overlay, focused)
        }
    }
}

struct UserInterfaceStateWrite {
    settings: ShellStateSettings,
    acknowledgement: Option<oneshot::Sender<bool>>,
}

/// Serializes shell-state persistence on the application's existing Tokio runtime.
#[derive(Clone)]
pub(crate) struct UserInterfaceStateWriter {
    sender: mpsc::UnboundedSender<UserInterfaceStateWrite>,
}

impl UserInterfaceStateWriter {
    pub(crate) fn new(app: Arc<YachBackend>, runtime: &Handle) -> Self {
        let (sender, mut writes) = mpsc::unbounded_channel::<UserInterfaceStateWrite>();
        runtime.spawn(async move {
            while let Some(write) = writes.recv().await {
                let saved = save_shell_state(&app, write.settings).await;
                if let Some(acknowledgement) = write.acknowledgement {
                    let _ = acknowledgement.send(saved);
                }
            }
        });
        Self { sender }
    }

    pub(crate) fn save(&self, settings: ShellStateSettings) {
        let _ = self.sender.send(UserInterfaceStateWrite {
            settings,
            acknowledgement: None,
        });
    }

    pub(super) async fn save_onboarding(&self, settings: ShellStateSettings) -> bool {
        let (acknowledgement, result) = oneshot::channel();
        if self
            .sender
            .send(UserInterfaceStateWrite {
                settings,
                acknowledgement: Some(acknowledgement),
            })
            .is_err()
        {
            return false;
        }
        result.await.unwrap_or(false)
    }
}

pub(crate) trait UserInterfaceStatePersistence: Send + Sync {
    fn save(&self, settings: ShellStateSettings);
    fn save_onboarding(
        &self,
        settings: ShellStateSettings,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>>;
}

impl UserInterfaceStatePersistence for UserInterfaceStateWriter {
    fn save(&self, settings: ShellStateSettings) {
        UserInterfaceStateWriter::save(self, settings);
    }

    fn save_onboarding(
        &self,
        settings: ShellStateSettings,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        Box::pin(UserInterfaceStateWriter::save_onboarding(self, settings))
    }
}

pub(crate) fn transition_element(
    overlay: AnyElement,
    overlay_type: Overlay,
    phase: Option<TransitionPhase>,
    generation: u64,
    width: gpui::Pixels,
    height: gpui::Pixels,
    reduced_motion: bool,
) -> AnyElement {
    let element = div()
        .size_full()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .child(overlay);
    if reduced_motion || phase.is_none() {
        return element.into_any_element();
    }

    let animation = Animation::new(OVERLAY_TRANSITION_DURATION).with_easing(overlay_transition_easing);
    let identity = ElementId::Integer(generation);
    match (overlay_type, phase.expect("transition phase checked above")) {
        (Overlay::TopbarMenu, _) => element.into_any_element(),
        (Overlay::TicketFlyover, TransitionPhase::Entering) => element
            .with_animation(identity, animation, move |element, progress| {
                element.left(px(width.as_f32() * (1.0 - progress)))
            })
            .into_any_element(),
        (Overlay::TicketFlyover, TransitionPhase::Exiting) => element
            .with_animation(identity, animation, move |element, progress| {
                element.left(px(width.as_f32() * progress))
            })
            .into_any_element(),
        (_, TransitionPhase::Entering) => element
            .with_animation(identity, animation, move |element, progress| {
                element.top(px(-height.as_f32() * (1.0 - progress)))
            })
            .into_any_element(),
        (_, TransitionPhase::Exiting) => element
            .with_animation(identity, animation, move |element, progress| {
                element.top(px(-height.as_f32() * progress))
            })
            .into_any_element(),
    }
}

pub(crate) fn overlay_transition_easing(progress: f32) -> f32 {
    1.0 - (1.0 - progress).powi(3)
}

async fn save_shell_state(app: &YachBackend, settings: ShellStateSettings) -> bool {
    let result = async {
        dispatch_save_config_section(
            &app.harness_connection().bus_requests,
            SaveConfigSectionInput {
                section: SHELL_STATE_SECTION.to_owned(),
                value: serde_json::to_value(settings)?,
            },
        )
        .await?;
        Ok::<(), aves::config::ConfigError>(())
    }
    .await;

    if let Err(error) = result {
        tracing::error!(%error, "Shell state was not saved");
        false
    } else {
        true
    }
}

#[cfg(test)]
mod test {
    use gpui::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
        VisualContext as _, Window, div,
    };

    use super::{Overlay, OverlayCoordinator, transition_element};

    struct OverlayBoundsView {
        overlay: Overlay,
        phase: Option<super::TransitionPhase>,
        generation: u64,
    }

    impl Render for OverlayBoundsView {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let size = window.viewport_size();
            div().size_full().child(transition_element(
                div()
                    .size_full()
                    .debug_selector(|| "overlay-surface".to_owned())
                    .into_any_element(),
                self.overlay,
                self.phase,
                self.generation,
                size.width,
                size.height,
                false,
            ))
        }
    }

    #[gpui::test]
    async fn full_window_overlay_bounds_survive_entry_stable_and_exit() {
        let mut app = TestAppContext::single();

        for overlay in [
            Overlay::ApplicationSettings,
            Overlay::KeyboardShortcuts,
            Overlay::TicketFlyover,
        ] {
            let mut coordinator = OverlayCoordinator::default();
            coordinator.open_initial(overlay, None);
            let (root, cx) = app.add_window_view(|_, _| OverlayBoundsView {
                overlay,
                phase: coordinator.phase(),
                generation: coordinator.generation(),
            });
            let window_size = cx.update(|window, _| window.bounds().size);
            assert_overlay_bounds(cx, &root, overlay, &coordinator, window_size);

            assert!(!coordinator.complete_transition());
            assert_overlay_bounds(cx, &root, overlay, &coordinator, window_size);

            coordinator.dismiss();
            assert_overlay_bounds(cx, &root, overlay, &coordinator, window_size);
        }
    }

    #[test]
    fn every_identity_is_exclusive_and_suppresses_proximity() {
        let overlays = [
            Overlay::ApplicationSettings,
            Overlay::CommandPalette,
            Overlay::KeyboardShortcuts,
            Overlay::TopbarMenu,
            Overlay::TicketFlyover,
        ];
        for overlay in overlays {
            let mut coordinator = OverlayCoordinator::default();
            coordinator.open_initial(overlay, None);
            assert_eq!(coordinator.current(), Some(overlay));
            assert!(coordinator.has_overlay());
            assert!(!coordinator.proximity_reveals_allowed());
        }
    }

    #[test]
    fn immediate_surfaces_open_and_dismiss_without_transition() {
        for overlay in [Overlay::TopbarMenu] {
            let mut coordinator = OverlayCoordinator::default();
            coordinator.open_initial(overlay, None);
            assert_eq!(coordinator.phase(), None);
            coordinator.dismiss();
            assert_eq!(coordinator.current(), None);
            assert_eq!(coordinator.phase(), None);
            assert!(coordinator.proximity_reveals_allowed());
            assert!(coordinator.focus_restore_pending);
        }
    }

    #[test]
    fn toggling_each_identity_dismisses_it() {
        for overlay in [
            Overlay::ApplicationSettings,
            Overlay::CommandPalette,
            Overlay::KeyboardShortcuts,
            Overlay::TopbarMenu,
            Overlay::TicketFlyover,
        ] {
            let mut coordinator = OverlayCoordinator::default();
            coordinator.open_initial(overlay, None);
            coordinator.toggle_with_focus(overlay, None);
            if overlay.animates_lifecycle() {
                assert_eq!(coordinator.phase(), Some(super::TransitionPhase::Exiting));
            } else {
                assert_eq!(coordinator.current(), None);
            }
        }
    }

    #[test]
    fn opening_immediate_surface_hands_off_without_sliding() {
        let mut coordinator = OverlayCoordinator::default();
        coordinator.open_initial(Overlay::ApplicationSettings, None);
        coordinator.open_with_focus(Overlay::TopbarMenu, None);
        assert_eq!(coordinator.current(), Some(Overlay::TopbarMenu));
        assert_eq!(coordinator.phase(), None);
        assert_eq!(coordinator.pending, None);
    }

    #[test]
    fn immediate_surface_handoff_to_animated_surface_starts_fresh_entry() {
        let mut coordinator = OverlayCoordinator::default();
        coordinator.open_initial(Overlay::TopbarMenu, None);
        coordinator.open_with_focus(Overlay::ApplicationSettings, None);
        assert_eq!(coordinator.current(), Some(Overlay::ApplicationSettings));
        assert_eq!(coordinator.phase(), Some(super::TransitionPhase::Entering));
    }

    #[test]
    fn animated_overlay_handoff_keeps_outgoing_until_transition_completes() {
        let mut coordinator = OverlayCoordinator::default();
        coordinator.open_initial(Overlay::ApplicationSettings, None);
        coordinator.open_with_focus(Overlay::KeyboardShortcuts, None);
        assert_eq!(coordinator.current(), Some(Overlay::ApplicationSettings));
        assert_eq!(coordinator.pending, Some(Overlay::KeyboardShortcuts));
        assert!(coordinator.complete_transition());
        assert_eq!(coordinator.current(), Some(Overlay::KeyboardShortcuts));
        assert_eq!(coordinator.phase(), Some(super::TransitionPhase::Entering));
    }

    #[test]
    fn ticket_flyover_dismissal_restores_focus_after_its_exit_transition() {
        let mut coordinator = OverlayCoordinator::default();
        coordinator.open_unfocused(Overlay::TicketFlyover);
        let generation = coordinator.generation();

        assert_eq!(coordinator.current(), Some(Overlay::TicketFlyover));
        assert_eq!(coordinator.phase(), Some(super::TransitionPhase::Entering));
        assert!(coordinator.has_overlay());

        coordinator.dismiss();
        assert_eq!(coordinator.phase(), Some(super::TransitionPhase::Exiting));
        assert!(coordinator.generation() > generation);
        assert!(!coordinator.proximity_reveals_allowed());

        assert!(!coordinator.complete_transition());
        assert_eq!(coordinator.current(), None);
        assert!(coordinator.focus_restore_pending);
        assert!(coordinator.proximity_reveals_allowed());
    }

    #[test]
    fn ticket_flyover_hands_off_to_existing_surfaces_after_its_exit() {
        for next in [Overlay::ApplicationSettings, Overlay::CommandPalette] {
            let mut coordinator = OverlayCoordinator::default();
            coordinator.open_unfocused(Overlay::TicketFlyover);
            coordinator.open_with_focus(next, None);

            assert_eq!(coordinator.current(), Some(Overlay::TicketFlyover));
            assert_eq!(coordinator.pending, Some(next));
            assert_eq!(coordinator.phase(), Some(super::TransitionPhase::Exiting));

            assert!(coordinator.complete_transition());
            assert_eq!(coordinator.current(), Some(next));
            assert_eq!(coordinator.phase(), Some(super::TransitionPhase::Entering));
        }
    }

    fn assert_overlay_bounds(
        cx: &mut gpui::VisualTestContext,
        root: &gpui::Entity<OverlayBoundsView>,
        overlay: Overlay,
        coordinator: &OverlayCoordinator,
        window_size: gpui::Size<gpui::Pixels>,
    ) {
        let phase = coordinator.phase();
        cx.update_window_entity(root, |view, _, _| {
            view.overlay = overlay;
            view.phase = phase;
            view.generation = coordinator.generation();
        });
        cx.update(|window, app| {
            window.draw(app).clear(app);
        });

        let bounds = cx
            .debug_bounds("overlay-surface")
            .expect("overlay surface should be rendered");
        assert_eq!(
            bounds.size, window_size,
            "{overlay:?} {phase:?} must cover the whole window"
        );
        if phase.is_none() {
            assert_eq!(
                bounds.origin,
                gpui::Point::default(),
                "stable {overlay:?} must retain absolute window origin"
            );
        }
    }
}
