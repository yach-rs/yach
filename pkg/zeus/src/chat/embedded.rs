//! The inputs a page needs to embed a chat bound to an existing session (the Manage tabs).

use std::path::PathBuf;

use corv::DiscussSessionId;
use gpui::{App, AppContext as _, Entity, Window};
use tokio::sync::watch;

use crate::application::shell::services::DomainServices;
use crate::chat::ChatPage;
use crate::settings::store::AssistantReadingSettings;
use hermes::DiscussBridge;

/// Prepared inputs for a retained chat bound to an existing Discuss session.
#[derive(Clone)]
pub(crate) struct EmbeddedChatInputs {
    pub(crate) bridge: DiscussBridge,
    pub(crate) reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) config_dir: PathBuf,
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
                self.reading.clone(),
                id,
                false,
                window,
                cx,
            )
        })
    }
}
