use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, Context, Entity, FocusHandle, IntoElement, Render, ScrollAnchor, ScrollHandle, Window,
    div, px,
};
use gpui_kit::component::{ActiveTheme, FocusTrapElement as _, Selectable as _, button::ButtonVariants as _};
use tokio::{
    runtime::Handle,
    sync::{broadcast, watch},
};

use aves::bus::BusRpcContext;

use hades::app::YachBackend;
use hades::enclave::EnclaveCredentialService;
use hades::publishing::PublishingSudoService;
use hades::utils::credentials::{CredentialOwner, CredentialSupplyState};
use {
    crate::application::theme::page_heading, crate::application::theme::section_heading, crate::components::Button,
    crate::labels::settings as labels,
};
use {
    crate::settings::store::AppearanceSettings, crate::settings::store::NotificationRouteSettings,
    crate::settings::store::set_notifications,
};

use super::super::edit::SaveFuture;
use super::types::{Area, AreaView};

type CloseHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type BoxedCloseHandler = Box<dyn Fn(&mut Window, &mut App)>;

/// Visual order of the sections. Desktop has no section of its own: Notifications shows it.
pub(super) const ORDER: [Area; 8] = [
    super::flow::AREA,
    Area::Discuss,
    super::knowledge::AREA,
    Area::Identity,
    super::terminal::AREA,
    super::appearance::AREA,
    super::notifications::AREA,
    super::accounts::AREA,
];

fn visible_areas() -> impl Iterator<Item = Area> {
    ORDER
        .into_iter()
        .filter(|&area| area != super::accounts::AREA)
}

/// The full-window Settings sheet; area views own their respective data and controls.
pub(crate) struct ApplicationSettings {
    close: CloseHandler,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    anchors: [ScrollAnchor; 9],
    expanded: [bool; 9],
    areas: [AnyView; 9],
}

impl ApplicationSettings {
    /// Creates the retained settings overlay from its close action and areas.
    pub(crate) fn new(
        cx: &mut Context<Self>,
        close: impl Fn(&mut Window, &mut App) + 'static,
        areas: [AreaView; 9],
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let scroll_handle = ScrollHandle::default();

        Self {
            close: Rc::new(close),
            focus_handle,
            anchors: std::array::from_fn(|_| ScrollAnchor::for_handle(scroll_handle.clone())),
            scroll_handle,
            expanded: [false; 9],
            areas,
        }
    }

    /// Focuses the sheet after the overlay coordinator opens or resumes it.
    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    /// Reveal the existing identity and machines section.
    pub(crate) fn show_machines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.jump_to(Area::Identity, window, cx);
    }

    fn toggle_section(&mut self, area: Area, cx: &mut Context<Self>) {
        let index = area.index();
        self.expanded[index] = !self.expanded[index];
        cx.notify();
    }

    fn jump_to(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) {
        self.expanded[area.index()] = true;
        self.anchors[area.index()].scroll_to(window, cx);
        cx.notify();
    }

    fn section(&self, area: Area, cx: &mut Context<Self>) -> AnyElement {
        let index = area.index();
        let expanded = self.expanded[index];
        let content = self.areas[index].clone();
        let desktop = (area == super::notifications::AREA).then(|| self.areas[super::desktop::AREA.index()].clone());
        let header = Button::new(area.id())
            .ghost()
            .child(section_heading(area.title()))
            .dropdown_caret(true)
            .selected(expanded)
            .toggled(expanded)
            .rounded(px(2.0))
            .w_full()
            .min_h(px(48.0))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(area, cx)));

        let mut section = div()
            .id(area.id())
            .anchor_scroll(Some(self.anchors[index].clone()))
            .w_full()
            .pb(px(8.0))
            .mb(px(8.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(header);

        if expanded {
            section = section.child(
                div()
                    .w_full()
                    .mt(px(8.0))
                    .mb(px(16.0))
                    .p(px(24.0))
                    .bg(cx.theme().sidebar)
                    .border_1()
                    .border_color(cx.theme().border)
                    .flex()
                    .flex_col()
                    .gap(px(20.0))
                    .children(desktop)
                    .child(content),
            );
        }

        section.into_any_element()
    }
}

pub(crate) struct SettingsInputs {
    pub(crate) domains: crate::application::shell::services::DomainServices,
    pub(crate) runtime: Handle,
    pub(crate) application: Arc<YachBackend>,
    pub(crate) notifications: watch::Receiver<bool>,
    pub(crate) notification_routes: watch::Receiver<NotificationRouteSettings>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) data_dir: PathBuf,
    pub(crate) broadcasts: broadcast::Receiver<hades::utils::events::YachBroadcast>,
    pub(crate) credential_owner: Arc<CredentialOwner>,
    pub(crate) credential_service: Arc<dyn tyto::MessagingRuntimeService>,
    pub(crate) enclave_credentials: Arc<dyn EnclaveCredentialService>,
    pub(crate) publishing: Arc<dyn PublishingSudoService>,
    pub(crate) credential_supply: CredentialSupplyState,
    pub(crate) close: BoxedCloseHandler,
}

impl Render for ApplicationSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections: Vec<_> = visible_areas().map(|area| self.section(area, cx)).collect();
        let bird: &'static [u8] = if cx.theme().is_dark() {
            include_bytes!("../../../../content/logos/yach_mark_dark.svg")
        } else {
            include_bytes!("../../../../content/logos/yach_mark_light.svg")
        };
        let close = Rc::clone(&self.close);
        let close_button = Button::new("settings-close")
            .text()
            .label(labels::CLOSE_WITH_ESCAPE)
            .rounded(px(2.0))
            .min_h(px(32.0))
            .on_click(move |_, window, cx| close(window, cx));
        let navigation: Vec<_> = visible_areas()
            .map(|area| {
                let link = Button::new(area.jump_id())
                    .text()
                    .label(area.title())
                    .rounded(px(2.0))
                    .min_h(px(32.0))
                    .on_click(cx.listener(move |this, _, window, cx| this.jump_to(area, window, cx)));
                div().flex().flex_col().items_start().child(link)
            })
            .collect();

        div()
            .id("settings-sheet")
            .size_full()
            .flex()
            .flex_row()
            .justify_center()
            .items_start()
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .bg(cx.theme().background)
            .child(
                div()
                    .w_full()
                    .max_w(px(1000.0))
                    .flex()
                    .flex_col()
                    .p(px(crate::components::layout::PAGE_GUTTER))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .mb(px(24.0))
                            .child(
                                div()
                                    .text_color(cx.theme().foreground)
                                    .child(page_heading(labels::TITLE)),
                            )
                            .child(close_button),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(8.0))
                            .mb(px(28.0))
                            .children(navigation),
                    )
                    .children(sections)
                    .child(
                        div().flex().justify_center().pt(px(16.0)).child(
                            gpui::svg()
                                .data(bird)
                                .w(px(28.0))
                                .h(px(28.0))
                                .text_color(cx.theme().foreground),
                        ),
                    ),
            )
            .role(gpui::Role::Dialog)
            .aria_label(labels::TITLE)
            .focus_trap("settings-focus-trap", &self.focus_handle)
    }
}

/// Constructs the retained Settings sheet from the application's registered runtime state.
///
/// The shell calls this lazily from its Settings overlay branch, retains the returned entity
/// through `OverlayCoordinator::settings_surface`, then renders/focuses it. Supply the existing
/// Tokio handle, backend, notification watch and appearance watch from native startup; the
/// factory derives the authenticated Config request context and notification writer itself.
pub(crate) fn build_application_settings(cx: &mut App, inputs: SettingsInputs) -> Entity<ApplicationSettings> {
    let context = inputs.application.harness_connection().bus_requests;
    let initial_notifications = *inputs.notifications.borrow();
    let notification_app = Arc::clone(&inputs.application);

    let scroll_handle = ScrollHandle::default();
    let notification_writer = move |enabled| {
        let app = Arc::clone(&notification_app);
        Box::pin(async move {
            set_notifications(&app, enabled).await?;
            Ok(())
        }) as SaveFuture
    };
    let (views, close) = build(
        cx,
        inputs,
        initial_notifications,
        notification_writer,
        context,
        scroll_handle.clone(),
    );
    let settings = cx.new(|cx| ApplicationSettings::new(cx, close, views));
    settings.update(cx, |settings, _| {
        settings.scroll_handle = scroll_handle.clone();
        settings.anchors = std::array::from_fn(|_| ScrollAnchor::for_handle(scroll_handle.clone()));
    });
    settings
}

fn build(
    cx: &mut App,
    inputs: SettingsInputs,
    initial_notifications: bool,
    notification_writer: impl Fn(bool) -> SaveFuture + Send + Sync + 'static,
    context: BusRpcContext,
    scroll_handle: ScrollHandle,
) -> ([AreaView; 9], BoxedCloseHandler) {
    let accounts = super::accounts::view(
        cx,
        &inputs.runtime,
        context.clone(),
        super::accounts::AccountsServices {
            owner: inputs.credential_owner,
            service: inputs.credential_service,
            enclave_credentials: inputs.enclave_credentials,
            publishing: inputs.publishing,
        },
        inputs.credential_supply,
        [
            ScrollAnchor::for_handle(scroll_handle.clone()),
            ScrollAnchor::for_handle(scroll_handle.clone()),
            ScrollAnchor::for_handle(scroll_handle.clone()),
        ],
    );
    let views = [
        super::desktop::view(
            cx,
            &inputs.runtime,
            initial_notifications,
            inputs.notifications,
            notification_writer,
        ),
        super::flow::view(cx, &inputs.runtime, context.clone(), &inputs.data_dir),
        super::appearance::view(cx, &inputs.runtime, context.clone(), inputs.appearance),
        super::knowledge::view(cx, &inputs.runtime, context.clone(), inputs.data_dir, inputs.broadcasts),
        super::discuss::view(cx, &inputs.runtime, context.clone()),
        accounts.into(),
        super::machine_name::view(cx, inputs.domains),
        super::terminal::view(cx, &inputs.runtime, context.clone()),
        super::notifications::view(cx, &inputs.runtime, context.clone(), inputs.notification_routes),
    ];
    (views, inputs.close)
}
