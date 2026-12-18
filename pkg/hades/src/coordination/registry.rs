use std::collections::HashMap;
use std::sync::{Arc, RwLock, RwLockReadGuard};

use aves::coordination::{CoordinationError, DomainId};

use super::projection::CommittedProjection;

/// Read-only access to the committed projection of a live chain host.
pub trait LiveProjection: Send + Sync {
    /// Holds the host's committed projection for the duration of the read.
    fn read(&self) -> RwLockReadGuard<'_, CommittedProjection>;
}

/// Live chain hosts indexed by their coordination domain.
#[derive(Default)]
pub struct CoordinationRegistry {
    hosts: RwLock<HashMap<DomainId, Arc<dyn LiveProjection>>>,
}

impl CoordinationRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs or replaces the live host for a domain.
    pub fn install(&self, domain: DomainId, live: Arc<dyn LiveProjection>) {
        self.hosts
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .insert(domain, live);
    }

    /// Removes a host if it is registered.
    pub fn remove(&self, domain: DomainId) {
        self.hosts
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&domain);
    }

    /// Reads the live committed projection of a registered host.
    pub fn with_projection<R>(
        &self,
        domain: DomainId,
        f: impl FnOnce(&CommittedProjection) -> R,
    ) -> Result<R, CoordinationError> {
        let live = self
            .hosts
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(&domain)
            .cloned()
            .ok_or(CoordinationError::ChainNotHosted { domain })?;
        let projection = live.read();
        Ok(f(&projection))
    }
}

#[cfg(test)]
mod tests {
    use aves::coordination::{CoordinationError, DomainId};

    use super::CoordinationRegistry;

    #[test]
    fn missing_and_removed_hosts_are_not_hosted() {
        let registry = CoordinationRegistry::new();
        let domain = DomainId([1; 32]);
        registry.remove(domain);
        registry.remove(domain);
        assert!(matches!(
            registry.with_projection(domain, |_| ()),
            Err(CoordinationError::ChainNotHosted { domain: missing }) if missing == domain
        ));
    }
}
