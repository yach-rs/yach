use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::runtime::{Builder, Runtime as TokioRuntime};
use tokio::sync::{mpsc, watch};

#[cfg(feature = "qa")]
use aves::bus::BusRpcContext;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;

use crate::application_runtime::{
    Commands, ConfigWatches, CredentialOwner, CredentialSupplyState, DesktopAction, LaunchKind, LoggingConfig,
    Shutdown, YachInstance, recover_pending_adoption, register_config, run_cmd, setup_config, setup_tracing,
    unlock_daemon, with_shutdown,
};
use crate::application_ui::UserInterfaceInputs;
use crate::application_ui::labels::diagnostics;
use crate::backend::{YachBackend, YachHarnessPlug, YachStartOptions};
use crate::bridges::Bridges;
use crate::frontend::{WindowRunOptions, run_yach_window};
use crate::project::ensure_my_day_task;
use crate::utils::error::YachError;

pub struct YachApplication {
    app: Arc<YachBackend>,
    pub executor: TokioRuntime,
    bridges: Bridges,
    shutdown: Shutdown,
    instance: YachInstance,
    notifications: watch::Receiver<bool>,
    config_watches: ConfigWatches,
    credential_owner: Arc<CredentialOwner>,
    credential_supply: CredentialSupplyState,
    config_dir: PathBuf,
}

impl YachApplication {
    fn new(
        data_dir: PathBuf,
        executor: TokioRuntime,
        instance: YachInstance,
        shutdown: Shutdown,
    ) -> Result<Self, YachError> {
        let (discuss_stream_tx, discuss_stream_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
        let options = YachStartOptions {
            config_dir: data_dir.clone(),
            harness: YachHarnessPlug { discuss_stream_tx },
        };
        let (enabled, notifications) = watch::channel(true);
        let (peer_connectivity, _) = watch::channel(false);

        let mut app = executor.block_on(YachBackend::new(options))?;
        let mut config_watches = None;
        let mut credential_supply = None;
        let mut credential_owner = None;
        if let Err(error) = executor.block_on(shutdown.run_until_requested(async {
            let registered = register_config(&app, enabled.clone(), peer_connectivity.clone()).await?;
            app.start().await?;
            let owner = Arc::new(CredentialOwner::new(&data_dir)?);
            let supplied = owner
                .supply_startup(
                    &app.harness_connection().bus_requests,
                    Some(app.messaging_runtime_service()),
                )
                .await;
            credential_owner = Some(owner);
            credential_supply = Some(supplied);
            config_watches = Some(crate::application_runtime::load_config(&app, enabled, registered).await?);
            Ok(())
        })) {
            let _ = executor.block_on(app.shutdown());
            return Err(error);
        }
        let Some(config_watches) = config_watches else {
            let _ = executor.block_on(app.shutdown());
            return Err(YachError::ConfigServiceUnavailable);
        };
        let Some(credential_owner) = credential_owner else {
            let _ = executor.block_on(app.shutdown());
            return Err(YachError::ConfigServiceUnavailable);
        };
        let credential_supply = credential_supply.unwrap_or(CredentialSupplyState::Unavailable);

        let task_config_dir = data_dir.clone();
        let task_context = app.harness_connection().bus_requests.clone();
        executor.spawn(async move {
            if let Err(error) = ensure_my_day_task(&task_config_dir, &task_context).await {
                tracing::error!(?error, "My Day task provisioning failed");
            }
        });

        let app = Arc::new(app);
        let bridges = Bridges::new(Arc::clone(&app), &executor, notifications.clone(), discuss_stream_rx);

        Ok(Self {
            executor,
            app,
            bridges,
            shutdown,
            instance,
            notifications,
            config_watches,
            credential_owner,
            credential_supply,
            config_dir: data_dir,
        })
    }

    /// Prepares the shell's UI inputs from this runtime's services.
    pub(crate) fn ui_inputs(&self) -> UserInterfaceInputs {
        UserInterfaceInputs::new(
            Arc::clone(&self.app),
            self.bridges.discuss(),
            (
                self.executor.handle().clone(),
                self.notifications.clone(),
                self.config_watches.clone(),
                Arc::clone(&self.credential_owner),
                self.credential_supply.clone(),
                self.config_dir.clone(),
            ),
        )
    }

    /// The authenticated bus request context, used to seed QA profiles.
    #[cfg(feature = "qa")]
    pub(crate) fn bus_requests(&self) -> BusRpcContext {
        self.app.harness_connection().bus_requests
    }

    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    fn run_until_shutdown<F>(&self, operation: F) -> Result<(), YachError>
    where
        F: Future<Output = Result<(), YachError>>,
    {
        self.executor
            .block_on(self.shutdown.run_until_requested(operation))
    }

    pub fn shutdown(self) -> Result<(), YachError> {
        let result = self.executor.block_on(self.app.shutdown());
        self.executor.block_on(self.bridges.shutdown());
        let instance = self.executor.block_on(self.instance.close());

        drop(self.shutdown);
        drop(self.app);

        // Pending Tokio stdin reads cannot be cancelled and must not block process exit.
        self.executor.shutdown_background();
        result?;
        instance
    }
}

pub fn run_yach(
    config: Option<PathBuf>,
    command: Option<Commands>,
    verbose: bool,
    log_file: bool,
) -> Result<(), YachError> {
    let logging = LoggingConfig::from_startup(verbose, log_file);
    let kind = match &command {
        None => LaunchKind::Window,
        Some(Commands::Daemon { .. }) => LaunchKind::Daemon,
        Some(Commands::Machines { .. }) => LaunchKind::Command,
        Some(Commands::Version) => unreachable!("{}", diagnostics::VERSION_BEFORE_RUNTIME),
        #[cfg(feature = "qa")]
        Some(Commands::Qa(_)) => unreachable!("{}", diagnostics::QA_BEFORE_RUNTIME),
    };

    run_application(config, kind, logging, |runtime, actions, requests| match command {
        command @ (None | Some(Commands::Daemon { .. })) => {
            if matches!(command, Some(Commands::Daemon { unlock: true })) {
                runtime.run_until_shutdown(unlock_daemon(&runtime.app))?;
                if *runtime.shutdown_signal().borrow() {
                    return Ok(());
                }
            }
            run_yach_window(WindowRunOptions {
                app: Arc::clone(&runtime.app),
                ui_inputs: runtime.ui_inputs(),
                shutdown: runtime.shutdown_signal(),
                actions,
                requests,
                enabled: runtime.notifications.clone(),
                peer_connectivity: runtime.config_watches.peer_connectivity.clone(),
                headless: kind == LaunchKind::Daemon,
            })
        }
        Some(Commands::Machines { command }) => runtime.run_until_shutdown(run_cmd(command, Arc::clone(&runtime.app))),
        Some(Commands::Version) => unreachable!("{}", diagnostics::VERSION_BEFORE_RUNTIME),
        #[cfg(feature = "qa")]
        Some(Commands::Qa(_)) => unreachable!("{}", diagnostics::QA_BEFORE_RUNTIME),
    })
}

/// Starts the shared runtime for `kind`, runs `operation`, then performs the common cleanup.
pub(crate) fn run_application(
    config: Option<PathBuf>,
    kind: LaunchKind,
    logging: LoggingConfig,
    operation: impl FnOnce(
        &YachApplication,
        mpsc::Sender<DesktopAction>,
        mpsc::Receiver<DesktopAction>,
    ) -> Result<(), YachError>,
) -> Result<(), YachError> {
    let executor = Builder::new_multi_thread().enable_all().build()?;
    let shutdown = Shutdown::new(&executor)?;

    setup_tracing(logging)?;
    let data_dir = setup_config(config)?;

    let (actions, requests) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let Some(instance) = executor.block_on(YachInstance::claim(&data_dir, kind, actions.clone()))? else {
        tracing::info!("Yach is already running for this configuration");
        executor.shutdown_background();
        return Ok(());
    };

    if let Err(error) = executor.block_on(recover_pending_adoption(&data_dir)) {
        let _ = executor.block_on(instance.close());
        executor.shutdown_background();
        return Err(error);
    }
    let runtime = YachApplication::new(data_dir, executor, instance, shutdown)?;
    with_shutdown(runtime, |runtime| operation(runtime, actions, requests))
}
