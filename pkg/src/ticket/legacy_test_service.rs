use std::path::PathBuf;
use std::sync::Arc;

use aves::bus::BusRpcContext;
use tokio::sync::broadcast;

use crate::utils::events::YachBroadcast;

/// Test-only compatibility fixture for the relocated legacy assertions.
pub(super) struct ReadinessService {
    pub(super) config_dir: Arc<PathBuf>,
    pub(super) bus_requests: Arc<BusRpcContext>,
    pub(super) broadcasts: broadcast::Receiver<YachBroadcast>,
}

impl Clone for ReadinessService {
    fn clone(&self) -> Self {
        Self {
            config_dir: Arc::clone(&self.config_dir),
            bus_requests: Arc::clone(&self.bus_requests),
            broadcasts: self.broadcasts.resubscribe(),
        }
    }
}

impl ReadinessService {
    pub(super) fn config_dir(&self) -> &std::path::Path {
        self.config_dir.as_ref().as_path()
    }
    /// Creates the shared readiness service from application-owned runtime inputs.
    pub(super) fn new(
        config_dir: PathBuf,
        bus_requests: BusRpcContext,
        broadcasts: broadcast::Receiver<YachBroadcast>,
    ) -> Self {
        Self {
            config_dir: Arc::new(config_dir),
            bus_requests: Arc::new(bus_requests),
            broadcasts,
        }
    }
}
