//! The inputs a page needs to embed a chat bound to an existing session (the Manage tabs).

use std::rc::Rc;

use corv::DiscussSessionId;
use gpui::{App, AppContext as _, Entity, Window};
use tokio::sync::watch;

use crate::application::shell::services::DomainServices;
use crate::chat::ChatPage;
use crate::settings::store::{AssistantReadingSettings, ReadingScope};
use hermes::DiscussBridge;

type EmbeddedClick = Rc<dyn Fn(&mut Window, &mut App)>;

/// A host page's own action in an embedded chat's info bar, drawn like the chat's rail buttons (Manage's
/// Workspace setup and Execution records).
#[derive(Clone)]
pub(crate) struct EmbeddedAction {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) on_click: EmbeddedClick,
}

/// Prepared inputs for a retained chat bound to an existing Discuss session.
#[derive(Clone)]
pub(crate) struct EmbeddedChatInputs {
    pub(crate) bridge: DiscussBridge,
    pub(crate) reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) reading_scope: ReadingScope,
}

impl EmbeddedChatInputs {
    pub(crate) fn bind(
        &self,
        id: DiscussSessionId,
        domains: &DomainServices,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<ChatPage> {
        cx.new(|cx| {
            ChatPage::new_embedded(
                self.bridge.clone(),
                domains,
                (self.reading.clone(), self.reading_scope),
                id,
                false,
                window,
                cx,
            )
        })
    }
}
