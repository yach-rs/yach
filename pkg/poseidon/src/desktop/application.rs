use std::fs::{canonicalize, create_dir_all};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use tokio::runtime::{Builder, Handle, Runtime as TokioRuntime};
use tokio::sync::{mpsc, oneshot, watch};

#[cfg(feature = "qa")]
use aves::bus::BusRpcContext;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;

use hades::app::{ProfileRoots, YachBackend, YachHarnessPlug, YachStartOptions};
use hades::utils::credentials::{CredentialOwner, CredentialSupplyState, HookSupplyState};
use hades::utils::pair::recover_pending_adoption;
use hermes::{BuildLinkBridge, PeerProof, PipeBridge, PipeHostServices};
use zeus::UserInterfaceInputs;
use zeus::app::{WindowRunOptions, WindowServices, run_yach_window};
use zeus::labels::diagnostics;
use zeus::settings::{ConfigWatches, load_config, register as register_config};
use zeus::utils::desktop_action::{DesktopAction, TrayControls};

use super::bridges::{Bridges, NotificationWatches, voice::voice_services};
use super::cli::Commands;
use super::logs::APP_IDENTIFIER;
use super::{
    LaunchKind, LoggingConfig, Shutdown, Tray, YachInstance, run_cmd, setup_tracing, unlock_daemon, until_requested,
    with_shutdown,
};
use crate::project::ensure_my_day_task;
use hades::utils::error::YachError;

/// The started backend, its bridges and the configuration they publish.
struct Services {
    app: Arc<YachBackend>,
    bridges: Bridges,
    _pipe: Option<PipeBridge>,
    peer_proof: watch::Receiver<Option<PeerProof>>,
    notifications: watch::Receiver<bool>,
    config_watches: ConfigWatches,
    credential_owner: Arc<CredentialOwner>,
    credential_supply: CredentialSupplyState,
    roots: ProfileRoots,
}

impl Services {
    /// Starts the backend and bridges on the current Tokio runtime.
    /// Returns `None` when `requested` turns true first; whatever had started is stopped again.
    async fn start(
        config_dir: PathBuf,
        roots: ProfileRoots,
        requested: watch::Receiver<bool>,
        actions: Option<mpsc::Sender<DesktopAction>>,
    ) -> Result<Option<Self>, YachError> {
        let (discuss_stream_tx, discuss_stream_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
        let (debate_stream_tx, debate_stream_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
        let options = YachStartOptions {
            config_dir,
            data_dir: roots.data_dir().to_path_buf(),
            cache_dir: roots.cache_dir().to_path_buf(),
            credential_store: None,
            harness: YachHarnessPlug {
                discuss_stream_tx,
                debate_stream_tx,
            },
        };
        let (enabled, notifications) = watch::channel(true);
        let (peer_connectivity, _) = watch::channel(false);

        tracing::debug!("startup: constructing backend");
        let mut app = YachBackend::new(options).await?;
        let discuss_bridge = hermes::DiscussBridge::new(
            Some(app.discuss_streaming_service()),
            Some(app.harness_connection().bus_requests),
        )
        .with_ticket_service(app.ticket_sudo_service())
        .with_project_service(app.project_sudo_service());
        app.session_enqueue_handle()
            .bind(Arc::new(discuss_bridge.clone()));
        let mut config_watches = None;
        let mut credential_supply = None;
        let mut credential_owner = None;
        if let Err(error) = until_requested(requested, async {
            let registered = register_config(&app, enabled.clone(), peer_connectivity.clone()).await?;
            app.start().await?;
            let owner = Arc::new(CredentialOwner::new(roots.data_dir())?);
            let supplied = owner
                .supply_startup(
                    &app.harness_connection().bus_requests,
                    Some(app.messaging_runtime_service()),
                )
                .await;
            match owner
                .supply_hooks_startup(Some(app.hooks_management_service()), Some(app.hooks_secret_service()))
                .await
            {
                HookSupplyState::Supplied { .. } => {}
                HookSupplyState::Unavailable => tracing::warn!("Webhook credential restoration unavailable"),
                HookSupplyState::Partial { failures, .. } => {
                    for failure in failures {
                        tracing::warn!(source_id = %failure.source_id, kind = ?failure.kind, "Unable to restore webhook credential");
                    }
                }
            }
            credential_owner = Some(owner);
            credential_supply = Some(supplied);
            config_watches = Some(load_config(&app, enabled, registered).await?);
            Ok(())
        })
        .await
        {
            let _ = app.shutdown().await;
            return Err(error);
        }
        let (Some(config_watches), Some(credential_owner)) = (config_watches, credential_owner) else {
            let _ = app.shutdown().await;
            return Ok(None);
        };
        let credential_supply = credential_supply.unwrap_or(CredentialSupplyState::Unavailable);

        let task_roots = roots.clone();
        let task_context = app.harness_connection().bus_requests.clone();
        tokio::spawn(async move {
            if let Err(error) = ensure_my_day_task(&task_roots, &task_context).await {
                tracing::error!(?error, "My Day task provisioning failed");
            }
        });

        tracing::debug!("startup: backend started; starting bridges");
        let app = Arc::new(app);
        // Construct the bridge and store before the pipe so host composition can share them.
        let bridges = Bridges::new(
            Arc::clone(&app),
            discuss_bridge,
            &Handle::current(),
            NotificationWatches {
                enabled: notifications.clone(),
                routes: config_watches.notification_routes.clone(),
                actions,
            },
            config_watches.plugins.clone(),
            discuss_stream_rx,
            debate_stream_rx,
        );
        let pipe = app.machine_peer_services().as_ref().map(PipeBridge::new);
        if let Some(pipe) = &pipe
            && let Err(error) = pipe.install_user_host(PipeHostServices {
                gate: app.gate_sudo_service(),
                auth: app.auth_sudo_service(),
                project: app.project_sudo_service(),
                ticket: app.ticket_sudo_service(),
                reviews: app.reviews_sudo_service(),
                requests: app.harness_connection().bus_requests.clone(),
                admission: app.subscribe_admission_changes(),
                bridge: bridges.discuss(),
                store: bridges.store(),
                roots: roots.clone(),
                terminal_factory: zeus::headless_terminal_factory(
                    app.harness_connection().bus_requests,
                    Handle::current(),
                ),
                build_links: BuildLinkBridge::new(app.workshop_sudo_service(), app.harness_connection().bus_requests),
            })
        {
            tracing::error!(%error, "Could not install peer pipe host");
        }
        let peer_proof = forward_peer_proofs(pipe.as_ref());
        bridges.store().follow_models(roots.cache_dir());
        hades::utils::acp_registry::start(roots.cache_dir());
        Ok(Some(Self {
            app,
            bridges,
            _pipe: pipe,
            peer_proof,
            notifications,
            config_watches,
            credential_owner,
            credential_supply,
            roots,
        }))
    }

    fn ui_inputs(&self, runtime: Handle) -> UserInterfaceInputs {
        UserInterfaceInputs::new(
            Arc::clone(&self.app),
            self.bridges.discuss(),
            self.bridges.store(),
            self.peer_proof.clone(),
            (
                runtime,
                self.notifications.clone(),
                self.config_watches.clone(),
                Arc::clone(&self.credential_owner),
                self.credential_supply.clone(),
                self.roots.clone(),
            ),
            voice_services(),
        )
    }

    async fn stop(self) -> Result<(), YachError> {
        tracing::debug!("shutdown: operation returned; stopping backend");
        let result = self.app.shutdown().await;
        tracing::debug!(ok = result.is_ok(), "shutdown: backend stopped; stopping bridges");
        self.bridges.shutdown().await;
        result
    }
}

/// Keeps proof handling independent of application-frame host composition.
fn forward_peer_proofs(bridge: Option<&PipeBridge>) -> watch::Receiver<Option<PeerProof>> {
    let (proofs, peer_proof) = watch::channel(None);
    let Some(bridge) = bridge else {
        return peer_proof;
    };
    let mut received = bridge.subscribe_proofs();
    tokio::spawn(async move {
        loop {
            match received.recv().await {
                Ok(proof) => {
                    proofs.send_replace(Some(proof));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    peer_proof
}

pub struct YachApplication {
    pub executor: TokioRuntime,
    services: Services,
    shutdown: Shutdown,
    instance: YachInstance,
}

impl YachApplication {
    fn new(
        config_dir: PathBuf,
        roots: ProfileRoots,
        executor: TokioRuntime,
        instance: YachInstance,
        shutdown: Shutdown,
    ) -> Result<Self, YachError> {
        let started = executor.block_on(Services::start(config_dir, roots, shutdown.subscribe(), None))?;
        let Some(services) = started else {
            return Err(YachError::ConfigServiceUnavailable);
        };
        Ok(Self {
            executor,
            services,
            shutdown,
            instance,
        })
    }

    /// Prepares the shell's UI inputs from this runtime's services.
    #[cfg(feature = "qa")]
    pub(crate) fn ui_inputs(&self) -> UserInterfaceInputs {
        self.services.ui_inputs(self.executor.handle().clone())
    }

    /// The backend, whose user-only services seed QA profiles.
    #[cfg(feature = "qa")]
    pub(crate) fn backend(&self) -> &YachBackend {
        &self.services.app
    }

    /// The authenticated bus request context, used to seed QA profiles.
    #[cfg(feature = "qa")]
    pub(crate) fn bus_requests(&self) -> BusRpcContext {
        self.services.app.harness_connection().bus_requests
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
        let result = self.executor.block_on(self.services.stop());
        tracing::debug!("shutdown: bridges stopped; releasing instance");
        let instance = self.executor.block_on(self.instance.close());
        tracing::debug!(ok = instance.is_ok(), "shutdown: instance released; dropping runtime");

        drop(self.shutdown);

        // Pending Tokio stdin reads cannot be cancelled and must not block process exit.
        self.executor.shutdown_background();
        result?;
        instance
    }
}

pub fn run_yach(
    config: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    command: Option<Commands>,
    verbose: bool,
    log_file: bool,
) -> Result<(), YachError> {
    let logging = LoggingConfig::from_startup(verbose, log_file);
    let restart = match command {
        None => run_window(config, data_dir, LaunchKind::Window, logging, false)?,
        Some(Commands::Daemon { unlock }) => run_window(config, data_dir, LaunchKind::Daemon, logging, unlock)?,
        Some(Commands::Machines { command }) => {
            run_application(config, data_dir, LaunchKind::Command, logging, |runtime, _, _| {
                runtime.run_until_shutdown(run_cmd(command, Arc::clone(&runtime.services.app)))
            })?;
            false
        }
        Some(Commands::Version) => unreachable!("{}", diagnostics::VERSION_BEFORE_RUNTIME),
        #[cfg(feature = "qa")]
        Some(Commands::Qa(_)) => unreachable!("{}", diagnostics::QA_BEFORE_RUNTIME),
    };
    if restart {
        Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .spawn()?;
    }
    Ok(())
}

/// What every launch sets up before its backend starts.
struct Prepared {
    executor: TokioRuntime,
    shutdown: Shutdown,
    config_dir: PathBuf,
    roots: ProfileRoots,
    instance: YachInstance,
    actions: mpsc::Sender<DesktopAction>,
    requests: mpsc::Receiver<DesktopAction>,
}

fn default_config_dir() -> Result<PathBuf, YachError> {
    Ok(dirs::config_dir()
        .ok_or(YachError::DataDirectoryUnavailable)?
        .join("yach"))
}

/// Where this launch keeps its configuration: `--config`/`YACH_CONFIG`, else the OS config directory's `yach/`.
fn setup_config(config_dir: Option<PathBuf>) -> Result<PathBuf, YachError> {
    let config_dir = match config_dir {
        Some(path) => path,
        None => default_config_dir()?,
    };
    create_dir_all(&config_dir)?;
    Ok(canonicalize(config_dir)?)
}

/// Resolves the launch roots and claims the data profile's instance.
fn prepare(
    config: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    kind: LaunchKind,
    logging: LoggingConfig,
) -> Result<Option<Prepared>, YachError> {
    let executor = Builder::new_multi_thread().enable_all().build()?;
    let shutdown = Shutdown::new(&executor)?;

    let config_dir = setup_config(config)?;
    let data_dir = match data_dir {
        Some(path) => path,
        None if cfg!(target_os = "macos") => default_config_dir()?,
        None => dirs::data_dir()
            .ok_or(YachError::DataDirectoryUnavailable)?
            .join(APP_IDENTIFIER),
    };
    create_dir_all(&data_dir)?;
    let data_dir = canonicalize(data_dir)?;
    let cache_dir = dirs::cache_dir()
        .ok_or(YachError::DataDirectoryUnavailable)?
        .join(APP_IDENTIFIER);
    create_dir_all(&cache_dir)?;
    let roots = ProfileRoots::new(data_dir, canonicalize(cache_dir)?);
    setup_tracing(logging, roots.data_dir())?;

    let (actions, requests) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let Some(instance) = executor.block_on(YachInstance::claim(roots.data_dir(), kind, actions.clone()))? else {
        tracing::info!("Yach is already running for this data directory");
        executor.shutdown_background();
        return Ok(None);
    };

    if let Err(error) = executor.block_on(recover_pending_adoption(roots.data_dir())) {
        let _ = executor.block_on(instance.close());
        executor.shutdown_background();
        return Err(error);
    }
    Ok(Some(Prepared {
        executor,
        shutdown,
        config_dir,
        roots,
        instance,
        actions,
        requests,
    }))
}

/// Starts the shared runtime for `kind`, runs `operation`, then performs the common cleanup.
pub(crate) fn run_application(
    config: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    kind: LaunchKind,
    logging: LoggingConfig,
    operation: impl FnOnce(
        &YachApplication,
        mpsc::Sender<DesktopAction>,
        mpsc::Receiver<DesktopAction>,
    ) -> Result<(), YachError>,
) -> Result<(), YachError> {
    let Some(prepared) = prepare(config, data_dir, kind, logging)? else {
        return Ok(());
    };
    let Prepared {
        executor,
        shutdown,
        config_dir,
        roots,
        instance,
        actions,
        requests,
    } = prepared;
    let runtime = YachApplication::new(config_dir, roots, executor, instance, shutdown)?;
    with_shutdown(runtime, |runtime| operation(runtime, actions, requests))
}

/// The window and daemon launch: GPUI starts at once and paints the splash while the backend starts on Tokio.
/// Returns whether a desktop action requested a restart.
fn run_window(
    config: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    kind: LaunchKind,
    logging: LoggingConfig,
    unlock: bool,
) -> Result<bool, YachError> {
    let Some(prepared) = prepare(config, data_dir, kind, logging)? else {
        return Ok(false);
    };
    let Prepared {
        executor,
        shutdown,
        config_dir,
        roots,
        instance,
        actions,
        requests,
    } = prepared;
    // Startup stops on a shutdown signal or when the window loop ends first.
    let (cancel, cancelled) = watch::channel(false);
    let mut signal = shutdown.subscribe();
    let forward = cancel.clone();
    executor.spawn(async move {
        if signal.wait_for(|requested| *requested).await.is_ok() {
            forward.send_replace(true);
        }
    });
    let (ready_tx, ready) = oneshot::channel();
    let handle = executor.handle().clone();
    let notification_actions = actions.clone();
    let startup = executor.spawn(async move {
        let services = match Services::start(config_dir, roots, cancelled.clone(), Some(notification_actions)).await {
            Ok(Some(services)) => services,
            Ok(None) => return (None, Ok(())),
            Err(error) => {
                let _ = ready_tx.send(Err(error.to_string()));
                return (None, Err(error));
            }
        };
        if unlock {
            if let Err(error) = until_requested(cancelled.clone(), unlock_daemon(&services.app)).await {
                let _ = ready_tx.send(Err(error.to_string()));
                return (Some(services), Err(error));
            }
            if *cancelled.borrow() {
                return (Some(services), Ok(()));
            }
        }
        let _ = ready_tx.send(Ok(WindowServices {
            app: Arc::clone(&services.app),
            ui_inputs: services.ui_inputs(handle),
            enabled: services.notifications.clone(),
            peer_connectivity: services.config_watches.peer_connectivity.clone(),
        }));
        (Some(services), Ok(()))
    });

    let outcome = {
        let _runtime_guard = executor.enter();
        catch_unwind(AssertUnwindSafe(|| {
            run_yach_window(WindowRunOptions {
                ready,
                shutdown: shutdown.subscribe(),
                actions,
                requests,
                headless: kind == LaunchKind::Daemon,
                make_tray: Box::new(|actions, notifications, peer_connectivity| {
                    Ok(Box::new(Tray::new(actions, notifications, peer_connectivity)?) as Box<dyn TrayControls>)
                }),
            })
        }))
    };
    cancel.send_replace(true);
    let (services, started) = match executor.block_on(startup) {
        Ok(result) => result,
        Err(error) => {
            tracing::error!(%error, "Backend startup task failed");
            (None, Ok(()))
        }
    };
    let stopped = match services {
        Some(services) => YachApplication {
            executor,
            services,
            shutdown,
            instance,
        }
        .shutdown(),
        None => {
            let closed = executor.block_on(instance.close());
            drop(shutdown);
            executor.shutdown_background();
            closed
        }
    };
    match outcome {
        Ok(result) => {
            let restart = result?;
            started?;
            stopped?;
            Ok(restart)
        }
        Err(panic) => {
            if let Err(error) = stopped {
                tracing::error!(%error, "Runtime shutdown failed after a panic");
            }
            resume_unwind(panic)
        }
    }
}
