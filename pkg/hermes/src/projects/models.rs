use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::{Event, RecursiveMode, Watcher as _, recommended_watcher};
use serde::Deserialize;
use tokio::sync::mpsc;

use hades::utils::acp_registry::{cached_models_icon, refresh_models_icon};

use super::{GlobalUnit, SharedProjects, StoreChange};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const LOGO_REFRESH: Duration = Duration::from_secs(86_400);
const LOGO_RETRY: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Logo {
    bytes: Option<Arc<[u8]>>,
    in_flight: bool,
    retry_at: Option<Instant>,
}

/// The display-only subset of the models.dev catalog.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct ModelCatalog(HashMap<String, Provider>);

#[derive(Deserialize, PartialEq, Eq)]
struct Provider {
    name: String,
    models: HashMap<String, Model>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Model {
    name: String,
}

impl ModelCatalog {
    /// The display name for an exact provider ID.
    pub fn provider_name(&self, provider: &str) -> Option<&str> {
        self.0.get(provider).map(|entry| entry.name.as_str())
    }

    /// The display name for an exact provider and full model ID.
    pub fn model_name(&self, provider: &str, model: &str) -> Option<&str> {
        self.0
            .get(provider)?
            .models
            .get(model)
            .map(|entry| entry.name.as_str())
    }
}

impl SharedProjects {
    /// Starts following Corv's disposable catalog copy in the approved cache directory.
    pub fn follow_models(&self, cache_root: &Path) {
        let path = cache_root.join("models.dev/catalog.json");
        let inner = Arc::downgrade(&self.inner);
        self.inner.runtime.spawn(async move {
            let watch_path = path.clone();
            let watch = match tokio::task::spawn_blocking(move || watch_catalog(watch_path)).await {
                Ok(Ok(watch)) => Some(watch),
                Ok(Err(error)) => {
                    tracing::warn!(?error, "Could not watch the models catalog cache");
                    None
                }
                Err(error) => {
                    tracing::warn!(?error, "Models catalog watcher could not start");
                    None
                }
            };
            let mut watch = watch;
            loop {
                let Some(inner) = inner.upgrade() else { break };
                let store = Self { inner };
                let read_path = path.clone();
                if let Ok(Some(catalog)) = tokio::task::spawn_blocking(move || read_catalog(&read_path)).await {
                    let mut state = store.state();
                    if state.models.as_deref() != Some(&catalog) {
                        state.models = Some(Arc::new(catalog));
                        drop(state);
                        store.announce(StoreChange::Global(GlobalUnit::Models));
                    }
                }
                drop(store);
                let Some((changes, _)) = &mut watch else { break };
                if changes.recv().await.is_none() {
                    break;
                }
            }
        });
    }

    /// Returns the held catalog without filesystem or network access.
    pub fn models(&self) -> Option<Arc<ModelCatalog>> {
        self.state().models.clone()
    }

    /// Returns the held mark and schedules at most one background load per catalog provider.
    pub fn model_logo(&self, cache_root: &Path, provider: &str) -> Option<Arc<[u8]>> {
        let mut state = self.state();
        state.models.as_ref()?.provider_name(provider)?;
        let logo = state.model_logos.entry(provider.to_owned()).or_default();
        let held = logo.bytes.clone();
        if logo.in_flight || logo.retry_at.is_some_and(|at| Instant::now() < at) {
            return held;
        }
        logo.in_flight = true;
        drop(state);
        let (store, cache_root, provider) = (self.clone(), cache_root.to_owned(), provider.to_owned());
        self.inner.runtime.spawn(async move {
            if let Some(bytes) = cached_models_icon(&cache_root, &provider).await {
                store.update_model_logo(&provider, bytes);
            }
            let refreshed = refresh_models_icon(&cache_root, &provider).await;
            let delay = if let Some(bytes) = refreshed {
                store.update_model_logo(&provider, bytes);
                LOGO_REFRESH
            } else {
                LOGO_RETRY
            };
            let mut state = store.state();
            if let Some(logo) = state.model_logos.get_mut(&provider) {
                logo.in_flight = false;
                logo.retry_at = Some(Instant::now() + delay);
            }
        });
        held
    }

    fn update_model_logo(&self, provider: &str, bytes: Arc<[u8]>) {
        let mut state = self.state();
        let Some(logo) = state.model_logos.get_mut(provider) else {
            return;
        };
        if logo.bytes.as_ref() != Some(&bytes) {
            logo.bytes = Some(bytes);
            drop(state);
            self.announce(StoreChange::Global(GlobalUnit::Models));
        }
    }
}

fn watch_catalog(path: PathBuf) -> notify::Result<(mpsc::Receiver<()>, notify::RecommendedWatcher)> {
    let parent = path.parent().expect("catalog path has a parent");
    fs::create_dir_all(parent).map_err(notify::Error::io)?;
    let directory = parent.to_owned();
    let (tx, rx) = mpsc::channel(1);
    let mut watcher = recommended_watcher(move |event: notify::Result<Event>| {
        if event.is_ok_and(|event| !event.kind.is_access() && event.paths.contains(&path)) {
            let _ = tx.try_send(());
        }
    })?;
    watcher.watch(&directory, RecursiveMode::NonRecursive)?;
    Ok((rx, watcher))
}

fn read_catalog(path: &Path) -> Option<ModelCatalog> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let catalog: ModelCatalog = serde_json::from_slice(&bytes).ok()?;
    (!catalog.0.is_empty()).then_some(catalog)
}

#[cfg(test)]
mod tests {
    use super::ModelCatalog;

    #[test]
    fn models_are_keyed_by_provider_and_full_model_id() {
        let catalog: ModelCatalog = serde_json::from_str(
            r#"{
            "ollama-cloud":{"name":"Ollama Cloud","models":{}},
            "openrouter":{"name":"OpenRouter","models":{"openai/gpt-5.4":{"name":"GPT-5.4"}}}
        }"#,
        )
        .unwrap();
        assert_eq!(catalog.provider_name("ollama-cloud"), Some("Ollama Cloud"));
        assert_eq!(catalog.model_name("openrouter", "openai/gpt-5.4"), Some("GPT-5.4"));
        assert_eq!(catalog.model_name("openrouter", "gpt-5.4"), None);
    }
}
