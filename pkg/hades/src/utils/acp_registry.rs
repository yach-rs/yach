//! The public ACP agent registry: fetched the first time it is needed and cached for the rest of the run.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use corv::{DiscoveredProvider, DiscoveryOutcome, DiscoverySource, ProviderEnvironment, ProviderLaunch};
use serde::Deserialize;
use tokio::sync::OnceCell;
use tokio::task::JoinSet;

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const ICON_ORIGIN: &str = "https://cdn.agentclientprotocol.com/";
const MAX_REGISTRY_BYTES: usize = 4 * 1024 * 1024;
const MAX_ICON_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

static REGISTRY: OnceCell<Arc<Registry>> = OnceCell::const_new();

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
    /// Its package runner is on PATH; this does not prove sign-in.
    Launchable { launcher: Launcher, launch: ProviderLaunch },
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
    REGISTRY.get_or_try_init(fetch_registry).await.cloned()
}

/// Returns the registry only if an earlier load already succeeded.
pub(crate) fn cached() -> Option<Arc<Registry>> {
    REGISTRY.get().cloned()
}

/// The icon for a provider key: bundled for well-known providers, otherwise from the cached registry.
pub fn icon(id: &str) -> Option<Arc<[u8]>> {
    if let Some(agent) = WELL_KNOWN.iter().find(|agent| agent.id == id) {
        return Some(Arc::from(agent.icon));
    }
    cached()?.agent(id)?.icon.clone()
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
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| RegistryUnavailable)?;
    let bytes = fetch_bytes(&client, REGISTRY_URL, MAX_REGISTRY_BYTES)
        .await
        .ok_or(RegistryUnavailable)?;
    let catalog: Catalog = serde_json::from_slice(&bytes).map_err(|_| RegistryUnavailable)?;
    let runners = tokio::task::spawn_blocking(|| (on_path("npx"), on_path("uvx")))
        .await
        .map_err(|_| RegistryUnavailable)?;
    let (mut agents, icon_urls) = resolve(catalog, runners);
    let icons = fetch_icons(&client, icon_urls).await;
    for agent in &mut agents {
        agent.icon = icons.get(&agent.id).cloned();
    }
    Ok(Arc::new(Registry { agents }))
}

/// Decodes entries independently, so one malformed entry never hides the rest.
fn resolve(catalog: Catalog, (npx, uvx): (bool, bool)) -> (Vec<RegistryAgent>, Vec<(String, String)>) {
    let mut icon_urls = Vec::new();
    let mut agents: Vec<RegistryAgent> = catalog
        .agents
        .into_iter()
        .filter_map(|value| serde_json::from_value::<Entry>(value).ok())
        .filter(|entry| !entry.id.is_empty() && !entry.name.is_empty())
        .map(|entry| {
            if let Some(url) = entry.icon.filter(|url| url.starts_with(ICON_ORIGIN))
                && !WELL_KNOWN.iter().any(|agent| agent.id == entry.id)
            {
                icon_urls.push((entry.id.clone(), url));
            }
            let availability = availability(&entry.name, entry.distribution, npx, uvx);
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
        launcher,
        launch: ProviderLaunch {
            name: name.to_owned(),
            command: command.to_owned(),
            args,
            env,
        },
    }
}

async fn fetch_icons(client: &reqwest::Client, urls: Vec<(String, String)>) -> BTreeMap<String, Arc<[u8]>> {
    let mut requests = JoinSet::new();
    for (id, url) in urls {
        let client = client.clone();
        requests.spawn(async move { (id, fetch_bytes(&client, &url, MAX_ICON_BYTES).await) });
    }
    let mut icons = BTreeMap::new();
    while let Some(result) = requests.join_next().await {
        if let Ok((id, Some(bytes))) = result
            && bytes.trim_ascii_start().starts_with(b"<svg")
        {
            icons.insert(id, Arc::from(bytes));
        }
    }
    icons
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
fn on_path(command: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| is_executable(&directory.join(command)))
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
        let (agents, icons) = resolve(catalog(), (true, false));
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
        assert_eq!(*launcher, Launcher::Npx);
        assert_eq!(launch.command, "npx");
        assert_eq!(launch.args, ["-y", "@zeta/acp", "--acp"]);
        // Only registry-hosted icons are fetched, and well-known icons are bundled instead.
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].0, "zeta");
    }
}
