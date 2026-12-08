//! The public ACP agent registry and bounded, cached provider marks.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use corv::{DiscoveredProvider, DiscoveryOutcome, DiscoverySource, ProviderEnvironment, ProviderLaunch};
use serde::Deserialize;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinSet;

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const ICON_ORIGIN: &str = "https://cdn.agentclientprotocol.com/";
const MAX_REGISTRY_BYTES: usize = 4 * 1024 * 1024;
const MAX_ICON_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

static CACHE: OnceLock<PathBuf> = OnceLock::new();
static REGISTRY: LazyLock<watch::Sender<Option<Arc<Registry>>>> = LazyLock::new(|| watch::channel(None).0);
static LOAD: Mutex<()> = Mutex::const_new(());
const DAY: Duration = Duration::from_secs(86_400);

/// Starts background refresh under the Config-approved cache root once per process.
pub fn start(cache_root: &Path) {
    if CACHE.set(cache_root.join("acp-registry")).is_err() {
        return;
    }
    tokio::spawn(async {
        let mut ticks = tokio::time::interval(DAY);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticks.tick().await;
            let _guard = LOAD.lock().await;
            load_disk().await;
            match fetch_registry().await {
                Ok(registry) => {
                    REGISTRY.send_replace(Some(registry));
                }
                Err(_) => tracing::debug!("ACP registry refresh unavailable"),
            }
        }
    });
}

/// Watches successful catalog loads and refreshes.
pub fn watch_registry() -> watch::Receiver<Option<Arc<Registry>>> {
    REGISTRY.subscribe()
}

/// A provider shown first on every provider surface, with its registry icon bundled in the binary.
pub struct WellKnownAgent {
    /// Registry identity, also the provider key Yach saves.
    pub id: &'static str,
    /// Display name used until the registry has been read.
    pub identity: WellKnownProvider,
    /// The registry's one-colour SVG mark.
    pub(crate) icon: &'static [u8],
}

/// Stable identity for a bundled provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WellKnownProvider {
    Claude,
    Codex,
    Antigravity,
    Grok,
    OpenCode,
}

impl WellKnownProvider {
    /// The fixed registry identity, independent of presentation.
    pub const fn stable_name(self) -> &'static str {
        match self {
            Self::Claude => "claude-acp",
            Self::Codex => "codex-acp",
            Self::Antigravity => "antigravity-acp",
            Self::Grok => "grok-build",
            Self::OpenCode => "opencode",
        }
    }
}

/// Either a bundled identity or a registry-supplied display name.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderName {
    WellKnown(WellKnownProvider),
    Registry(String),
}

/// The well-known providers, in display order.
pub const WELL_KNOWN: [WellKnownAgent; 5] = [
    WellKnownAgent {
        id: WellKnownProvider::Claude.stable_name(),
        identity: WellKnownProvider::Claude,
        icon: include_bytes!("../../../content/logos/external/claude-acp.svg"),
    },
    WellKnownAgent {
        id: WellKnownProvider::Codex.stable_name(),
        identity: WellKnownProvider::Codex,
        icon: include_bytes!("../../../content/logos/external/codex-acp.svg"),
    },
    WellKnownAgent {
        id: WellKnownProvider::Antigravity.stable_name(),
        identity: WellKnownProvider::Antigravity,
        icon: include_bytes!("../../../content/logos/external/antigravity-acp.svg"),
    },
    WellKnownAgent {
        id: WellKnownProvider::Grok.stable_name(),
        identity: WellKnownProvider::Grok,
        icon: include_bytes!("../../../content/logos/external/grok-build.svg"),
    },
    WellKnownAgent {
        id: WellKnownProvider::OpenCode.stable_name(),
        identity: WellKnownProvider::OpenCode,
        icon: include_bytes!("../../../content/logos/external/opencode.svg"),
    },
];

/// The registry could not be fetched or decoded; nothing was cached, so a later load retries.
#[derive(Debug, Clone, Copy)]
pub struct RegistryUnavailable;

/// The package runner a registry entry launches through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Npx,
    Uvx,
}

/// Whether Yach can start a registry entry on this machine.
#[derive(Debug, Clone)]
pub enum Availability {
    /// A local executable or package runner is available; this does not prove sign-in.
    Launchable {
        launcher: Option<Launcher>,
        launch: ProviderLaunch,
    },
    /// It runs through a package runner that is not on PATH.
    MissingLauncher(Launcher),
    /// The registry only offers a binary download, which Yach does not install.
    NeedsInstall,
}

/// One registry entry with its live icon.
#[derive(Debug, Clone)]
pub struct RegistryAgent {
    pub id: String,
    pub(crate) name: String,
    pub(crate) version: Option<String>,
    pub(crate) description: Option<String>,
    pub icon: Option<Arc<[u8]>>,
    pub availability: Availability,
    /// The entry's website, else its repository: where installation is explained.
    pub install_page: Option<String>,
}

/// Every registry entry, sorted by display name.
#[derive(Debug)]
pub struct Registry {
    agents: Vec<RegistryAgent>,
}

impl Registry {
    pub fn agents(&self) -> &[RegistryAgent] {
        &self.agents
    }

    pub fn agent(&self, id: &str) -> Option<&RegistryAgent> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    /// A discovery outcome holding only the chosen launchable entry, so choosing saves just that provider.
    pub fn discovery_for(&self, id: &str) -> Option<(DiscoveredProvider, DiscoveryOutcome)> {
        let agent = self.agent(id)?;
        let Availability::Launchable { launch, .. } = &agent.availability else {
            return None;
        };
        let provider = DiscoveredProvider {
            id: agent.id.clone(),
            version: agent.version.clone(),
            description: agent.description.clone(),
            launch: launch.clone(),
        };
        let outcome = DiscoveryOutcome {
            source: DiscoverySource::Live,
            providers: vec![provider.clone()],
            path_lookup_complete: true,
        };
        Some((provider, outcome))
    }
}

/// Returns the registry, fetching it and its icons on first use.
pub async fn load() -> Result<Arc<Registry>, RegistryUnavailable> {
    if let Some(registry) = cached() {
        return Ok(registry);
    }
    let _guard = LOAD.lock().await;
    load_disk().await;
    if let Some(registry) = cached() {
        return Ok(registry);
    }
    let registry = fetch_registry().await?;
    REGISTRY.send_replace(Some(registry.clone()));
    Ok(registry)
}

/// Returns the registry only if an earlier load already succeeded.
pub(crate) fn cached() -> Option<Arc<Registry>> {
    REGISTRY.borrow().clone()
}

/// The registry's icon, falling back to a bundled mark for a well-known provider.
pub fn icon(id: &str) -> Option<Arc<[u8]>> {
    if let Some(icon) = cached().and_then(|registry| registry.agent(id)?.icon.clone()) {
        return Some(icon);
    }
    if let Some(agent) = WELL_KNOWN.iter().find(|agent| agent.id == id) {
        return Some(Arc::from(agent.icon));
    }
    None
}

/// The display name for a provider key, if the registry or the well-known list names it.
pub fn display_name(id: &str) -> Option<ProviderName> {
    if let Some(agent) = cached().as_deref().and_then(|registry| registry.agent(id)) {
        return Some(ProviderName::Registry(agent.name.clone()));
    }
    WELL_KNOWN
        .iter()
        .find(|agent| agent.id == id)
        .map(|agent| ProviderName::WellKnown(agent.identity))
}

#[derive(Deserialize)]
struct Catalog {
    agents: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    name: String,
    version: Option<String>,
    description: Option<String>,
    icon: Option<String>,
    website: Option<String>,
    repository: Option<String>,
    #[serde(default)]
    distribution: Distribution,
}

#[derive(Default, Deserialize)]
struct Distribution {
    npx: Option<Package>,
    uvx: Option<Package>,
}

#[derive(Deserialize)]
struct Package {
    package: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

async fn fetch_registry() -> Result<Arc<Registry>, RegistryUnavailable> {
    let client = client().ok_or(RegistryUnavailable)?;
    let bytes = fetch_bytes(&client, REGISTRY_URL, MAX_REGISTRY_BYTES)
        .await
        .ok_or(RegistryUnavailable)?;
    let catalog: Catalog = serde_json::from_slice(&bytes).map_err(|_| RegistryUnavailable)?;
    let registry = assemble_registry(catalog, Some(&client)).await?;
    if let Some(root) = CACHE.get() {
        save_file(root.join("registry.json"), bytes).await;
    }
    Ok(registry)
}

async fn load_disk() {
    if cached().is_some() {
        return;
    }
    let Some(root) = CACHE.get() else { return };
    let Some(bytes) = read_file(root.join("registry.json"), MAX_REGISTRY_BYTES).await else {
        return;
    };
    let Ok(catalog) = serde_json::from_slice(&bytes) else {
        return;
    };
    if let Ok(registry) = assemble_registry(catalog, None).await {
        REGISTRY.send_replace(Some(registry));
    }
}

async fn assemble_registry(
    catalog: Catalog,
    client: Option<&reqwest::Client>,
) -> Result<Arc<Registry>, RegistryUnavailable> {
    let (mut agents, icon_urls) = tokio::task::spawn_blocking(move || {
        let path = std::env::var_os("PATH");
        let runners = (on_path(path.as_deref(), "npx"), on_path(path.as_deref(), "uvx"));
        tracing::debug!(
            path_present = path.is_some(),
            npx = runners.0,
            uvx = runners.1,
            "Checked ACP package runners on PATH"
        );
        let binary_path = if cfg!(target_os = "macos") {
            path.as_deref()
        } else {
            None
        };
        resolve(catalog, runners, binary_path)
    })
    .await
    .map_err(|_| RegistryUnavailable)?;
    if agents.is_empty() {
        return Err(RegistryUnavailable);
    }
    let icons = fetch_icons(client, icon_urls).await;
    for agent in &mut agents {
        agent.icon = icons.get(&agent.id).cloned();
    }
    Ok(Arc::new(Registry { agents }))
}

/// Decodes entries independently, so one malformed entry never hides the rest.
fn resolve(
    catalog: Catalog,
    (npx, uvx): (bool, bool),
    binary_path: Option<&OsStr>,
) -> (Vec<RegistryAgent>, Vec<(String, String)>) {
    let mut icon_urls = Vec::new();
    let mut agents: Vec<RegistryAgent> = catalog
        .agents
        .into_iter()
        .filter_map(|value| serde_json::from_value::<Entry>(value).ok())
        .filter(|entry| !entry.id.is_empty() && !entry.name.is_empty())
        .map(|entry| {
            if let Some(url) = entry.icon.filter(|url| url.starts_with(ICON_ORIGIN)) {
                icon_urls.push((entry.id.clone(), url));
            }
            let availability = local_binary(&entry.id, &entry.name, binary_path)
                .unwrap_or_else(|| availability(&entry.name, entry.distribution, npx, uvx));
            if valid_id(&entry.id) {
                let (outcome, launcher) = match &availability {
                    Availability::Launchable { launcher: None, .. } => ("local binary", None),
                    Availability::Launchable { launcher, .. } => ("package runner", *launcher),
                    Availability::MissingLauncher(launcher) => ("missing package runner", Some(*launcher)),
                    Availability::NeedsInstall => ("no supported local launch", None),
                };
                tracing::debug!(provider = %entry.id, outcome, ?launcher, "Resolved ACP provider availability");
            }
            RegistryAgent {
                id: entry.id,
                name: entry.name,
                version: entry.version,
                description: entry.description,
                icon: None,
                availability,
                install_page: entry.website.or(entry.repository),
            }
        })
        .collect();
    agents.sort_by_key(|agent| agent.name.to_lowercase());
    (agents, icon_urls)
}

/// Only known local commands are probed; registry archive paths are not local launch instructions.
fn local_binary(id: &str, name: &str, path: Option<&OsStr>) -> Option<Availability> {
    let path = path?;
    let (command, args): (&str, &[&str]) = match id {
        "opencode" => ("opencode", &["acp"]),
        "antigravity-acp" => ("agy_acp_server.par", &[]),
        _ => return None,
    };
    let resolved = std::env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(command))
        .filter(|candidate| is_executable(candidate))
        .find_map(|candidate| candidate.into_os_string().into_string().ok());
    tracing::debug!(
        provider = id,
        command,
        found = resolved.is_some(),
        "Checked ACP executable on PATH"
    );
    Some(Availability::Launchable {
        launcher: None,
        launch: ProviderLaunch {
            name: name.to_owned(),
            command: resolved?,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: Vec::new(),
        },
    })
}

fn availability(name: &str, distribution: Distribution, npx: bool, uvx: bool) -> Availability {
    let (launcher, package, available) = match (distribution.npx, distribution.uvx) {
        (Some(package), _) if !package.package.is_empty() => (Launcher::Npx, package, npx),
        (_, Some(package)) if !package.package.is_empty() => (Launcher::Uvx, package, uvx),
        _ => return Availability::NeedsInstall,
    };
    if !available {
        return Availability::MissingLauncher(launcher);
    }
    let mut args = Vec::new();
    let command = match launcher {
        Launcher::Npx => {
            args.push("-y".to_owned());
            "npx"
        }
        Launcher::Uvx => "uvx",
    };
    args.push(package.package);
    args.extend(package.args);
    let env = package
        .env
        .into_iter()
        .map(|(name, value)| ProviderEnvironment { name, value })
        .collect();
    Availability::Launchable {
        launcher: Some(launcher),
        launch: ProviderLaunch {
            name: name.to_owned(),
            command: command.to_owned(),
            args,
            env,
        },
    }
}

async fn fetch_icons(client: Option<&reqwest::Client>, urls: Vec<(String, String)>) -> BTreeMap<String, Arc<[u8]>> {
    let mut requests = JoinSet::new();
    for (id, url) in urls {
        if !valid_id(&id) {
            continue;
        }
        let client = client.cloned();
        let path = CACHE
            .get()
            .map(|root| root.join("icons").join([id.as_str(), ".svg"].concat()));
        requests.spawn(async move { (id, load_icon(client.as_ref(), path, &url).await) });
    }
    let mut icons = BTreeMap::new();
    while let Some(result) = requests.join_next().await {
        if let Ok((id, Some(bytes))) = result {
            icons.insert(id, bytes);
        }
    }
    icons
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Ok(svg) = roxmltree::Document::parse(text) else {
        return false;
    };
    svg.root_element()
        .has_tag_name(("http://www.w3.org/2000/svg", "svg"))
        && svg
            .descendants()
            .filter(|node| node.is_element())
            .all(|node| {
                !matches!(
                    node.tag_name().name(),
                    "script" | "style" | "foreignObject" | "image" | "feImage"
                ) && node.attributes().all(|attribute| {
                    attribute.name() != "style"
                        && !attribute.name().starts_with("on")
                        && (attribute.name() != "href" || attribute.value().starts_with('#'))
                        && !attribute.value().contains("url(")
                })
            })
}

async fn load_icon(client: Option<&reqwest::Client>, path: Option<PathBuf>, url: &str) -> Option<Arc<[u8]>> {
    if let Some(client) = client
        && let Some(bytes) = fetch_bytes(client, url, MAX_ICON_BYTES)
            .await
            .filter(|bytes| valid_svg(bytes))
    {
        if let Some(path) = path {
            save_file(path, bytes.clone()).await;
        }
        return Some(Arc::from(bytes));
    }
    read_file(path?, MAX_ICON_BYTES)
        .await
        .filter(|bytes| valid_svg(bytes))
        .map(Arc::from)
}

/// Reads a cached models.dev provider mark without downloading it.
pub async fn cached_models_icon(root: &Path, id: &str) -> Option<Arc<[u8]>> {
    load_icon(None, Some(models_icon_path(root, id)?), "").await
}

/// Refreshes a models.dev provider mark, retaining the last good copy on failure.
pub async fn refresh_models_icon(root: &Path, id: &str) -> Option<Arc<[u8]>> {
    let path = models_icon_path(root, id)?;
    let url = ["https://models.dev/logos/", id, ".svg"].concat();
    load_icon(client().as_ref(), Some(path), &url).await
}

fn models_icon_path(root: &Path, id: &str) -> Option<PathBuf> {
    valid_id(id).then(|| root.join("models.dev/logos").join([id, ".svg"].concat()))
}

async fn read_file(path: PathBuf, limit: usize) -> Option<Vec<u8>> {
    tokio::task::spawn_blocking(move || {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() <= limit).then_some(bytes)
    })
    .await
    .ok()
    .flatten()
}

async fn save_file(path: PathBuf, bytes: Vec<u8>) {
    let result = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let parent = path.parent().expect("cache file has a parent");
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&bytes)?;
        file.persist(path)?;
        Ok(())
    })
    .await;
    if !matches!(result, Ok(Ok(()))) {
        tracing::warn!(?result, "Could not publish provider cache file");
    }
}

/// A bounded GET; any failure, non-success status or oversized body yields nothing.
async fn fetch_bytes(client: &reqwest::Client, url: &str, limit: usize) -> Option<Vec<u8>> {
    let mut response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

/// Looks the runner up on PATH only; nothing is executed and no other location is searched.
fn on_path(path: Option<&OsStr>, command: &str) -> bool {
    let Some(path) = path else {
        return false;
    };
    std::env::split_paths(path).any(|directory| is_executable(&directory.join(command)))
}

#[cfg(unix)]
fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &std::path::Path) -> bool {
    [
        path.to_path_buf(),
        path.with_extension("exe"),
        path.with_extension("cmd"),
    ]
    .iter()
    .any(|candidate| std::fs::metadata(candidate).is_ok_and(|metadata| metadata.is_file()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Availability, Catalog, Launcher, resolve};

    fn catalog() -> Catalog {
        serde_json::from_value(json!({"agents": [
            {"id": "zeta", "name": "Zeta", "icon": "https://cdn.agentclientprotocol.com/registry/v1/latest/zeta.svg",
             "distribution": {"npx": {"package": "@zeta/acp", "args": ["--acp"]}}},
            {"id": "opencode", "name": "OpenCode", "website": "https://opencode.ai",
             "icon": "https://cdn.agentclientprotocol.com/registry/v1/latest/opencode.svg",
             "distribution": {"binary": {}}},
            {"id": "alpha", "name": "alpha", "icon": "https://elsewhere.example/alpha.svg",
             "distribution": {"uvx": {"package": "alpha-acp"}}},
            {"id": "", "name": "Nameless"},
            {"id": "broken", "name": 7}
        ]}))
        .expect("fixture catalog")
    }

    #[test]
    fn entries_resolve_by_runner_presence_and_sort_by_name() {
        let (agents, icons) = resolve(catalog(), (true, false), None);
        let ids: Vec<_> = agents.iter().map(|agent| agent.id.as_str()).collect();
        assert_eq!(ids, ["alpha", "opencode", "zeta"]);
        assert!(matches!(
            agents[0].availability,
            Availability::MissingLauncher(Launcher::Uvx)
        ));
        assert!(matches!(agents[1].availability, Availability::NeedsInstall));
        assert_eq!(agents[1].install_page.as_deref(), Some("https://opencode.ai"));
        let Availability::Launchable { launcher, launch } = &agents[2].availability else {
            panic!("npx entry should launch when npx is on PATH");
        };
        assert_eq!(*launcher, Some(Launcher::Npx));
        assert_eq!(launch.command, "npx");
        assert_eq!(launch.args, ["-y", "@zeta/acp", "--acp"]);
        assert_eq!(
            icons.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            ["zeta", "opencode"]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn discovery_keeps_the_executable_path_for_local_opencode() {
        use std::fs::{set_permissions, write};
        use std::os::unix::fs::PermissionsExt as _;

        let bin = tempfile::tempdir().unwrap();
        let executable = bin.path().join("opencode");
        write(&executable, []).unwrap();
        set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (agents, _) = resolve(catalog(), (false, false), Some(bin.path().as_os_str()));
        let registry = super::Registry { agents };
        let (provider, _) = registry.discovery_for("opencode").unwrap();

        assert_eq!(provider.launch.command, executable.to_str().unwrap());
        assert_eq!(provider.launch.args, ["acp"]);
    }

    #[test]
    fn logo_validation_rejects_path_escape_and_svg_external_resources() {
        assert!(!super::valid_id("../ollama-cloud"));
        assert!(super::valid_id("ollama-cloud"));
        assert!(super::valid_svg(
            br#"<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0H1"/></svg>"#
        ));
        assert!(!super::valid_svg(
            br#"<svg xmlns="http://www.w3.org/2000/svg"><use href="https://example.com/icon.svg"/></svg>"#
        ));
    }
}
