use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Stable Flow adapter identity for Yach broadcast routines.
pub const ROUTINE_EVENT_ADAPTER_KIND: &str = "yach_broadcast";

/// The wire domain and variant of a Yach root broadcast.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastSelector {
    pub domain: String,
    pub variant: String,
}

impl BroadcastSelector {
    /// Returns the persisted Flow adapter configuration.
    pub fn to_config(&self) -> Value {
        json!({ "domain": self.domain, "variant": self.variant })
    }

    /// Parses exactly two non-empty string fields.
    pub fn from_config(config: &Value) -> Option<Self> {
        let object = config.as_object()?;
        if object.len() != 2 {
            return None;
        }
        let domain = object.get("domain")?.as_str()?;
        let variant = object.get("variant")?.as_str()?;
        if domain.is_empty() || variant.is_empty() {
            return None;
        }
        Some(Self {
            domain: domain.to_owned(),
            variant: variant.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_round_trips_and_rejects_invalid_shapes() {
        let selector = BroadcastSelector {
            domain: "Ticket".into(),
            variant: "TicketChanged".into(),
        };
        assert_eq!(BroadcastSelector::from_config(&selector.to_config()), Some(selector));
        for invalid in [
            json!({"domain": "", "variant": "Changed"}),
            json!({"domain": "Ticket", "variant": ""}),
            json!({"domain": "Ticket", "variant": "Changed", "extra": true}),
            json!({"domain": 1, "variant": "Changed"}),
            json!({"domain": "Ticket", "variant": null}),
            json!({"domain": "Ticket"}),
            json!([]),
        ] {
            assert_eq!(BroadcastSelector::from_config(&invalid), None);
        }
    }
}
