use tracing::level_filters::LevelFilter;
use tracing_subscriber::{
    filter::Targets,
    fmt,
    layer::{Layer, SubscriberExt},
    registry,
    util::{SubscriberInitExt, TryInitError},
};

/// Startup logging policy for the native application.
#[derive(Clone, Copy)]
pub(crate) struct LoggingConfig {
    level: LevelFilter,
}

impl LoggingConfig {
    pub(crate) fn from_startup(verbose: bool) -> Self {
        Self {
            level: if verbose { LevelFilter::DEBUG } else { LevelFilter::INFO },
        }
    }

    fn targets(self) -> Targets {
        Targets::new().with_default(self.level).with_targets([
            ("agent_client_protocol", LevelFilter::INFO),
            ("blade_graphics::hal", LevelFilter::WARN),
            ("cranelift_codegen", LevelFilter::OFF),
            ("hyper_util::client", LevelFilter::INFO),
            ("keyring_core", LevelFilter::INFO),
            ("naga::back", LevelFilter::INFO),
            ("naga::back::spv::writer", LevelFilter::WARN),
            ("naga::front", LevelFilter::INFO),
            ("naga::proc", LevelFilter::INFO),
            ("naga::valid", LevelFilter::INFO),
            ("rmcp::service", LevelFilter::INFO),
            ("rustls::client", LevelFilter::INFO),
            ("turso_core", LevelFilter::INFO),
            ("wgpu_hal::gles::adapter", LevelFilter::INFO),
        ])
    }
}

/// Installs stdout tracing and the subscriber's built-in log compatibility bridge.
pub(crate) fn setup_tracing(config: LoggingConfig) -> Result<(), TryInitError> {
    registry()
        .with(
            fmt::layer()
                .with_writer(std::io::stdout)
                .with_filter(config.targets()),
        )
        .try_init()
}

#[cfg(test)]
mod tests {
    use tracing::Level;

    use super::LoggingConfig;

    #[test]
    fn normal_startup_keeps_info_and_filters_debug() {
        let targets = LoggingConfig::from_startup(false).targets();

        assert!(targets.would_enable("yach::read", &Level::INFO));
        assert!(!targets.would_enable("yach::read", &Level::DEBUG));
    }

    #[test]
    fn verbose_startup_keeps_app_debug_without_noisy_dependency_debug() {
        let targets = LoggingConfig::from_startup(true).targets();

        assert!(targets.would_enable("yach::read", &Level::DEBUG));
        assert!(!targets.would_enable("yach::read", &Level::TRACE));
        for target in [
            "agent_client_protocol",
            "hyper_util::client",
            "keyring_core",
            "rmcp::service",
            "rustls::client",
            "turso_core",
        ] {
            assert!(!targets.would_enable(target, &Level::DEBUG), "{target}");
            assert!(targets.would_enable(target, &Level::ERROR), "{target}");
        }
        assert!(!targets.would_enable("rmcp::service::client", &Level::DEBUG));
        assert!(!targets.would_enable("cranelift_codegen", &Level::ERROR));
    }
}
