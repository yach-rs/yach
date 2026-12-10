//! Restricted portable settings transfer. Config itself is never exposed to peers.

use std::collections::BTreeMap;
use std::future::Future;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::config::{
    GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section, dispatch_save_config_section,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::delegation::client::DelegationPeer;
use super::profile_transfer::{ProfileImportEntry, ProfileImportFailure, ProfileImportKind, ProfileImportOutcome};
use super::types::ProjectError;

const MAX_BYTES: usize = 1024 * 1024;
const SECTIONS: &[&str] = &[
    "appearance",
    "assistant_reading",
    "workshop_assistant_reading",
    "files_reader",
    "workshop_vault_reader",
    "sidebar_viewer_reader",
    "notifications",
    "keybinding_overrides",
    "desktop",
];

#[derive(Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
struct SettingsReply {
    sections: BTreeMap<String, Value>,
}

// These are the serialized defaults of the corresponding registered Zeus section types.
fn default_value(section: &str) -> Option<Value> {
    match section {
        "appearance" => {
            Some(json!({"selected_theme":"kit_dark", "selected_typography":"readable", "custom_typography":null}))
        }
        "assistant_reading" | "workshop_assistant_reading" => Some(json!({
            "colorization":"color", "typography":"readable", "text_scale":1.0_f32,
            "table_scale":1.0_f32, "header_scale":1.0_f32,
            "content_width": if section == "assistant_reading" { 1.0_f32 } else { 0.95_f32 },
            "line_height":1.5_f32, "alignment":"left", "line_breaks":"standard",
            "tool_calls":"default", "subagents":"default", "thinking":"default", "file_viewer_width":640.0_f32
        })),
        "files_reader" | "workshop_vault_reader" | "sidebar_viewer_reader" => {
            Some(json!({"show_line_numbers":true,"show_blame":false,"content_width_percent":100}))
        }
        "notifications" => Some(json!({"routes":{}})),
        "keybinding_overrides" => Some(json!({"version":1,"bindings":[]})),
        "desktop" => Some(json!({"notifications_enabled":true})),
        _ => None,
    }
}

// Desktop also holds machine connectivity; only the notification toggle is portable.
fn portable_value(section: &str, value: Value) -> Option<Value> {
    if !SECTIONS.contains(&section) {
        return None;
    }
    if section == "desktop" {
        return value
            .get("notifications_enabled")
            .and_then(Value::as_bool)
            .map(|enabled| json!({"notifications_enabled":enabled}));
    }
    let allowed = default_value(section)?;
    let allowed = allowed.as_object()?;
    let value = value.as_object()?;
    Some(Value::Object(
        value
            .iter()
            .filter(|(key, _)| allowed.contains_key(*key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    ))
}

pub(super) async fn read_portable_settings(context: &BusRpcContext) -> Result<BTreeMap<String, Value>, ProjectError> {
    let mut sections = BTreeMap::new();
    for &section in SECTIONS {
        let output = dispatch_get_config_section(
            context,
            GetConfigSectionInput {
                section: section.to_owned(),
            },
        )
        .await
        .map_err(|_| ProjectError::PairingFailed)?;
        let value = portable_value(section, output.value).ok_or(ProjectError::TaskDataInvalid)?;
        sections.insert(section.to_owned(), value);
        if serde_json::to_vec(&SettingsReply {
            sections: sections.clone(),
        })
        .map_or(true, |bytes| bytes.len() > MAX_BYTES)
        {
            return Err(ProjectError::TaskDataInvalid);
        }
    }
    Ok(sections)
}

pub(super) async fn import_portable_settings(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
) -> Vec<ProfileImportEntry> {
    let remote = match transport {
        Some(transport) => transport
            .call::<_, SettingsReply>(peer, "readPortableSettings", json!({}))
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        return vec![result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        )];
    };
    import_with(
        remote,
        |section| async move {
            dispatch_get_config_section(context, GetConfigSectionInput { section })
                .await
                .map(|output| output.value)
                .map_err(|_| ())
        },
        |section, value| async move {
            dispatch_save_config_section(context, SaveConfigSectionInput { section, value })
                .await
                .map(|_| ())
                .map_err(|_| ())
        },
    )
    .await
}

async fn import_with<R, RF, W, WF>(remote: SettingsReply, mut read: R, mut write: W) -> Vec<ProfileImportEntry>
where
    R: FnMut(String) -> RF,
    RF: Future<Output = Result<Value, ()>>,
    W: FnMut(String, Value) -> WF,
    WF: Future<Output = Result<(), ()>>,
{
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > MAX_BYTES) {
        return vec![result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        )];
    }
    let mut entries = Vec::new();
    for (section, value) in remote.sections {
        let Some(value) = portable_value(&section, value) else {
            continue;
        };
        let outcome = match read(section.clone()).await {
            Err(()) => ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
            Ok(mut local) => match (portable_value(&section, local.clone()), default_value(&section)) {
                (Some(portable), Some(default)) if portable == default => {
                    // Both values are objects: portable_value validates the remote and local sections.
                    if let (Some(local), Some(portable)) = (local.as_object_mut(), value.as_object()) {
                        local.extend(portable.clone());
                    }
                    match write(section.clone(), local).await {
                        Ok(()) => ProfileImportOutcome::Imported,
                        Err(()) => ProfileImportOutcome::Failed {
                            reason: ProfileImportFailure::SaveFailed,
                        },
                    }
                }
                (Some(_), Some(_)) => ProfileImportOutcome::AlreadyPresent,
                _ => ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            },
        };
        entries.push(result(Some(section), outcome));
    }
    entries
}

fn result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::PortableSettings,
        source_id,
        outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[tokio::test]
    async fn imports_only_allowed_default_sections_and_keeps_customized() {
        let remote = SettingsReply {
            sections: BTreeMap::from([
                ("appearance".into(), json!({"selected_theme":"other"})),
                ("notifications".into(), json!({"routes":{"x":false}})),
                ("chat_provider".into(), json!({"provider_image_dirs":{"x":"/secret"}})),
                (
                    "desktop".into(),
                    json!({"notifications_enabled":false,"peer_connectivity_enabled":true}),
                ),
            ]),
        };
        let writes = RefCell::new(Vec::new());
        let entries = import_with(
            remote,
            |section| async move {
                Ok(if section == "notifications" {
                    json!({"routes":{"x":true}})
                } else {
                    default_value(&section).unwrap()
                })
            },
            |section, value| {
                writes.borrow_mut().push((section, value));
                async { Ok(()) }
            },
        )
        .await;
        assert_eq!(entries.len(), 3);
        assert!(
            entries
                .iter()
                .any(|e| e.source_id.as_deref() == Some("notifications")
                    && matches!(e.outcome, ProfileImportOutcome::AlreadyPresent))
        );
        assert!(entries.iter().any(
            |e| e.source_id.as_deref() == Some("appearance") && matches!(e.outcome, ProfileImportOutcome::Imported)
        ));
        assert_eq!(
            writes.borrow()[1],
            ("desktop".to_owned(), json!({"notifications_enabled":false}))
        );
    }

    #[tokio::test]
    async fn desktop_import_preserves_local_connectivity_and_skips_customized_notifications() {
        for (notifications, expected_writes) in [(true, 1), (false, 0)] {
            let remote = SettingsReply {
                sections: BTreeMap::from([(
                    "desktop".into(),
                    json!({"notifications_enabled":false,"peer_connectivity_enabled":false}),
                )]),
            };
            let writes = RefCell::new(Vec::new());
            let entries = import_with(
                remote,
                |_| async move { Ok(json!({"notifications_enabled":notifications,"peer_connectivity_enabled":true})) },
                |section, value| {
                    writes.borrow_mut().push((section, value));
                    async { Ok(()) }
                },
            )
            .await;
            assert_eq!(writes.borrow().len(), expected_writes);
            if notifications {
                assert_eq!(
                    writes.borrow()[0].1,
                    json!({"notifications_enabled":false,"peer_connectivity_enabled":true})
                );
                assert!(matches!(entries[0].outcome, ProfileImportOutcome::Imported));
            } else {
                assert!(matches!(entries[0].outcome, ProfileImportOutcome::AlreadyPresent));
            }
        }
    }

    #[tokio::test]
    async fn every_section_preserves_extra_local_fields_and_rejects_remote_extras() {
        for &section in SECTIONS {
            let mut local = default_value(section).unwrap();
            local["local_only"] = json!("local");
            let mut peer = default_value(section).unwrap();
            peer["local_only"] = json!("remote");
            let remote = SettingsReply {
                sections: BTreeMap::from([(section.to_owned(), peer)]),
            };
            let writes = RefCell::new(Vec::new());
            let entries = import_with(
                remote,
                |_| {
                    let local = local.clone();
                    async move { Ok(local) }
                },
                |_, value| {
                    writes.borrow_mut().push(value);
                    async { Ok(()) }
                },
            )
            .await;
            assert!(matches!(entries[0].outcome, ProfileImportOutcome::Imported));
            assert_eq!(writes.borrow()[0]["local_only"], json!("local"));
        }
    }

    #[tokio::test]
    async fn oversized_reply_is_rejected_before_reads_or_writes() {
        let remote = SettingsReply {
            sections: BTreeMap::from([("appearance".into(), json!({"x":"x".repeat(MAX_BYTES)}))]),
        };
        let entries = import_with(
            remote,
            |_| async { panic!("unexpected read") },
            |_, _| async { panic!("unexpected write") },
        )
        .await;
        assert!(matches!(
            entries[0].outcome,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge
            }
        ));
    }
}
