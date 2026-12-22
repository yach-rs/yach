//! Session applicability and the latest authoritative command advertisements.

use std::collections::HashMap;

use serde::Deserialize;

/// The durable inventory's identity and cached advertisement for one chat.
#[derive(Clone)]
pub(super) struct SessionInventoryEntry {
    pub session: String,
    pub harness: String,
    pub acp_session_id: Option<String>,
    pub available_commands_json: Option<String>,
}

/// Command advertisements are independent of the bridge's bounded event history.
#[derive(Default)]
pub(super) struct Sessions {
    advertisements: HashMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct AdvertisedCommand {
    name: String,
}

impl Sessions {
    pub(super) fn applicable(&self, inventory: &[SessionInventoryEntry], harnesses: &[String]) -> Vec<String> {
        inventory
            .iter()
            .filter(|entry| !entry.harness.is_empty() && harnesses.contains(&entry.harness))
            .map(|entry| entry.session.clone())
            .collect()
    }

    pub(super) fn seed(&mut self, session: &str, available_commands_json: Option<&str>) {
        let commands = available_commands_json
            .and_then(|json| serde_json::from_str::<Vec<AdvertisedCommand>>(json).ok())
            .map(|commands| commands.into_iter().map(|command| command.name).collect());
        if let Some(commands) = commands {
            self.advertise(session, commands);
        } else {
            self.invalidate_connection(Some(session));
        }
    }

    pub(super) fn advertise(&mut self, session: &str, names: Vec<String>) {
        self.advertisements.insert(session.to_owned(), names);
    }

    pub(super) fn invalidate_connection(&mut self, session: Option<&str>) {
        if let Some(session) = session {
            self.advertisements.remove(session);
        } else {
            self.advertisements.clear();
        }
    }

    pub(super) fn available(&self, session: &str) -> Option<Vec<String>> {
        self.advertisements.get(session).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionInventoryEntry, Sessions};

    fn entry(session: &str, harness: &str) -> SessionInventoryEntry {
        SessionInventoryEntry {
            session: session.into(),
            harness: harness.into(),
            acp_session_id: None,
            available_commands_json: None,
        }
    }

    #[test]
    fn applicability_uses_only_inventory_and_exact_harness_identity() {
        let sessions = Sessions::default();
        let inventory = [
            entry("chat", "harness"),
            entry("chat-child", "other"),
            entry("unknown", ""),
        ];
        assert_eq!(
            sessions.applicable(&inventory, &["harness".into(), "".into()]),
            ["chat"]
        );
        assert!(sessions.applicable(&inventory, &["harn".into()]).is_empty());
        assert!(sessions.applicable(&[], &["harness".into()]).is_empty());
    }

    #[test]
    fn advertisements_replace_clear_and_invalidate_per_exact_session() {
        let mut sessions = Sessions::default();
        sessions.advertise("chat", vec!["first".into()]);
        sessions.advertise("chat-child", vec!["child".into()]);
        sessions.advertise("chat", vec!["second".into()]);
        assert_eq!(sessions.available("chat"), Some(vec!["second".into()]));
        sessions.advertise("chat", vec![]);
        assert_eq!(sessions.available("chat"), Some(vec![]));
        sessions.invalidate_connection(Some("chat"));
        assert_eq!(sessions.available("chat"), None);
        assert_eq!(sessions.available("chat-child"), Some(vec!["child".into()]));
        sessions.invalidate_connection(None);
        assert_eq!(sessions.available("chat-child"), None);
    }

    #[test]
    fn persisted_seed_distinguishes_empty_from_unknown() {
        let mut sessions = Sessions::default();
        sessions.seed("chat", Some(r#"[{"name":"one","description":"First"},{"name":"two"}]"#));
        assert_eq!(sessions.available("chat"), Some(vec!["one".into(), "two".into()]));
        sessions.seed("chat", Some("[]"));
        assert_eq!(sessions.available("chat"), Some(vec![]));
        for invalid in [None, Some("null"), Some("{"), Some(r#"[{"name":"one"},{}]"#)] {
            sessions.advertise("chat", vec!["old".into()]);
            sessions.seed("chat", invalid);
            assert_eq!(sessions.available("chat"), None);
        }
    }

    #[test]
    fn latch_survives_without_any_retained_events() {
        let mut sessions = Sessions::default();
        sessions.advertise("chat", vec!["command".into()]);
        for _ in 0..100 {
            assert_eq!(sessions.available("chat"), Some(vec!["command".into()]));
        }
    }
}
