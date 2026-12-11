//! One provider presentation for every surface: the registry's one-colour mark beside its display name.

use std::sync::Arc;

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px, svg};
use gpui_kit::component::ActiveTheme as _;

/// A provider's registry mark, tinted with the surrounding text colour; a quiet outline stands in when none is known.
#[derive(IntoElement)]
pub(crate) struct ProviderIcon {
    icon: Option<Arc<[u8]>>,
    size: f32,
}

impl ProviderIcon {
    pub(crate) fn new(icon: Option<Arc<[u8]>>) -> Self {
        Self { icon, size: 16.0 }
    }

    /// Section-identity size used by the well-known tiles.
    pub(crate) fn large(mut self) -> Self {
        self.size = 32.0;
        self
    }
}

impl RenderOnce for ProviderIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = px(self.size);
        match self.icon {
            Some(icon) => svg()
                .data(&icon)
                .size(size)
                .flex_none()
                .text_color(cx.theme().foreground)
                .into_any_element(),
            None => div()
                .size(size)
                .flex_none()
                .border_1()
                .border_dashed()
                .border_color(cx.theme().border)
                .rounded(px(2.0))
                .into_any_element(),
        }
    }
}

/// Icon and display name on one line, for provider rows and choices.
#[derive(IntoElement)]
pub(crate) struct ProviderMark {
    icon: Option<Arc<[u8]>>,
    name: SharedString,
}

impl ProviderMark {
    /// Uses the registry's presentation without changing the caller's provider key.
    pub(crate) fn from_registry(id: &str) -> Self {
        Self::new(
            hades::utils::acp_registry::icon(id),
            crate::labels::providers::registry_name(id),
        )
    }

    pub(crate) fn new(icon: Option<Arc<[u8]>>, name: impl Into<SharedString>) -> Self {
        Self {
            icon,
            name: name.into(),
        }
    }
}

impl RenderOnce for ProviderMark {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_w_0()
            .child(ProviderIcon::new(self.icon))
            .child(div().min_w_0().truncate().child(self.name))
    }
}
