use std::collections::BTreeMap;

use serde_json::Value;

use super::types::{Ticket, TicketError};

/// Decode a recorded shape without changing the original historical selectors.
pub(super) fn decode(shape: &Value) -> Result<(Ticket, BTreeMap<u32, &'static str>), TicketError> {
    let mut normalized = shape.clone();
    let mut historical_rules = BTreeMap::new();
    if let Some(entries) = normalized.get_mut("entries").and_then(Value::as_array_mut) {
        for entry in entries {
            let number = entry
                .get("stageNumber")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            if let Some(gate) = entry.pointer_mut("/definition/stage/stage/gate") {
                let rule = match gate.as_str() {
                    Some("flowCompletes") => Some("flow_completes"),
                    Some("flowCompletesWithApproval") => Some("flow_completes_with_approval"),
                    _ => None,
                };
                if let Some(rule) = rule {
                    if let Some(number) = number {
                        historical_rules.insert(number, rule);
                    }
                    *gate = Value::String("userOpen".to_owned());
                }
            }
        }
    }
    let ticket = serde_json::from_value(normalized)?;
    Ok((ticket, historical_rules))
}
