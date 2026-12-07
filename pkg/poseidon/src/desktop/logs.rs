use std::fs::create_dir_all;
use std::io::{self, stderr, stdout};
use std::path::Path;

use tracing::{Level, level_filters::LevelFilter};
use tracing_appender::rolling::{InitError, RollingFileAppender, Rotation};
use tracing_subscriber::{
    filter::Targets,
    fmt::{
        self,
        writer::{BoxMakeWriter, MakeWriterExt},
    },
    layer::{Layer, SubscriberExt},
    registry,
    util::{SubscriberInitExt, TryInitError},
};

pub(super) const APP_IDENTIFIER: &str = "me.yach";
const LOG_FILE_PREFIX: &str = "yach.log";
const LOG_FILES_KEPT: usize = 7;

/// Startup logging policy for the native application.
#[derive(Clone, Copy)]
pub(crate) struct LoggingConfig {
    level: LevelFilter,
    log_file: bool,
}

impl LoggingConfig {
    /// Selects debug logging for verbose startups and the rotated log file for `--log-file`.
    pub(crate) fn from_startup(verbose: bool, log_file: bool) -> Self {
        Self {
            level: if verbose { LevelFilter::DEBUG } else { LevelFilter::INFO },
            log_file,
        }
    }
}

/// Applies `level` by default and never lets a per-target cap exceed it.
fn targets(level: LevelFilter) -> Targets {
    let caps = [
        ("agent_client_protocol", LevelFilter::INFO),
        ("blade_graphics::hal", LevelFilter::WARN),
        ("cosmic_text", LevelFilter::INFO),
        ("cranelift_codegen", LevelFilter::OFF),
        ("hyper_util::client", LevelFilter::INFO),
        ("keyring_core", LevelFilter::INFO),
        ("naga::back", LevelFilter::INFO),
        ("naga::back::spv::writer", LevelFilter::WARN),
        ("naga::front", LevelFilter::INFO),
        ("naga::proc", LevelFilter::INFO),
        ("naga::valid", LevelFilter::INFO),
        ("rio_vt::performer::handler", LevelFilter::INFO),
        ("rmcp::service", LevelFilter::INFO),
        ("rustls::client", LevelFilter::INFO),
        ("turso_core", LevelFilter::INFO),
        ("wgpu_hal::gles::adapter", LevelFilter::INFO),
    ];
    Targets::new()
        .with_default(level)
        .with_targets(caps.map(|(target, cap)| (target, cap.min(level))))
}

/// Installs tracing and the subscriber's built-in log compatibility bridge.
///
/// With `--log-file`, everything at the configured level goes to the daily-rotated file under
/// the selected data directory; the console keeps warnings on stdout and errors on stderr.
pub(crate) fn setup_tracing(config: LoggingConfig, data_dir: &Path) -> Result<(), TryInitError> {
    let mut failure = None;
    let file = if config.log_file {
        log_file_appender(data_dir)
            .map_err(|error| failure = Some(error))
            .ok()
    } else {
        None
    };
    let (console_writer, console_level) = if file.is_some() {
        (
            BoxMakeWriter::new(stderr.with_max_level(Level::ERROR).or_else(stdout)),
            LevelFilter::WARN,
        )
    } else {
        (BoxMakeWriter::new(stdout), config.level)
    };
    let file = file.map(|appender| {
        fmt::layer()
            .with_ansi(false)
            .with_writer(appender)
            .with_filter(targets(config.level))
    });
    registry()
        .with(file)
        .with(
            fmt::layer()
                .with_writer(console_writer)
                .with_filter(targets(console_level)),
        )
        .try_init()?;
    match failure {
        Some(LogFileError::CreateDirectory(error)) => {
            tracing::warn!(%error, "log directory was not created; logging to the console");
        }
        Some(LogFileError::Open(error)) => {
            tracing::warn!(%error, "log file was not opened; logging to the console");
        }
        None => {}
    }
    Ok(())
}

/// Opens the daily-rotated log file, keeping a week of files, under the data directory.
fn log_file_appender(data_dir: &Path) -> Result<RollingFileAppender, LogFileError> {
    let directory = data_dir.join("logs");
    create_dir_all(&directory).map_err(LogFileError::CreateDirectory)?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .max_log_files(LOG_FILES_KEPT)
        .build(directory)
        .map_err(LogFileError::Open)
}

/// Why the rotated log file could not be opened; logging then stays on the console.
enum LogFileError {
    /// The log directory could not be created before opening the appender.
    CreateDirectory(io::Error),
    /// The rotated appender could not be initialized.
    Open(InitError),
}

#[cfg(test)]
mod tests {
    use std::fs::{read_dir, write};

    use tempfile::tempdir;
    use tracing::{Level, level_filters::LevelFilter};

    use super::{LogFileError, LoggingConfig, log_file_appender, targets};

    #[test]
    fn file_logging_creates_logs_on_first_run() {
        let data_dir = tempdir().unwrap();

        let appender = log_file_appender(data_dir.path());

        assert!(appender.is_ok());
        let mut files = read_dir(data_dir.path().join("logs")).unwrap();
        assert!(
            files
                .next()
                .unwrap()
                .unwrap()
                .file_type()
                .unwrap()
                .is_file()
        );
        assert!(files.next().is_none());
    }

    #[test]
    fn file_logging_reports_a_blocked_log_directory_before_opening_the_appender() {
        let data_dir = tempdir().unwrap();
        write(data_dir.path().join("logs"), []).unwrap();

        let appender = log_file_appender(data_dir.path());

        assert!(matches!(appender, Err(LogFileError::CreateDirectory(_))));
    }

    #[test]
    fn normal_startup_keeps_info_and_filters_debug() {
        let targets = targets(LoggingConfig::from_startup(false, false).level);

        assert!(targets.would_enable("yach::read", &Level::INFO));
        assert!(!targets.would_enable("yach::read", &Level::DEBUG));
    }

    #[test]
    fn verbose_startup_keeps_app_debug_without_noisy_dependency_debug() {
        let targets = targets(LoggingConfig::from_startup(true, true).level);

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

    #[test]
    fn redirected_console_caps_every_target_at_warnings() {
        let targets = targets(LevelFilter::WARN);

        assert!(targets.would_enable("yach::read", &Level::WARN));
        assert!(!targets.would_enable("yach::read", &Level::INFO));
        assert!(!targets.would_enable("turso_core", &Level::INFO));
    }
}
