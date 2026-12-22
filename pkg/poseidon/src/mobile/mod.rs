//! Mobile launch and backend lifecycle.

mod app_run;
mod bridges;
mod controller;
#[expect(
    clippy::disallowed_macros,
    reason = "User-facing text formatting is centralized in the label catalogs"
)]
mod labels;
mod network;
mod notifications;
mod pairing;
mod platform;
mod proof;
mod voice;

use std::io::Error;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use aves::config::{RegisterSectionInput, SectionRegistration};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use hades::app::{YachBackend, YachHarnessPlug, YachStartOptions};
use hades::utils::error::YachError;
use hades::utils::pair::recover_pending_adoption_with_store;
#[cfg(target_os = "android")]
use slint::android::AndroidApp;
use slint::{CloseRequestResponse, Weak};
use tokio::runtime::Builder;
use tokio::sync::{Mutex, mpsc};
use uranus::{ComponentHandle, MobileApp, MobilePreferences, PlatformError, Screen, set_screen};

use self::platform::{Context, Roots};

// Keep the original key so existing Chat visibility choices carry forward.
const MOBILE_PREFERENCES_SECTION: &str = "mobile_chat_viewing";

/// Owns the backend across startup, adoption restart, and shutdown.
#[derive(Clone)]
pub(crate) struct MobileSession {
    pub(crate) context: Context,
    ui: Weak<MobileApp>,
    backend: Arc<Mutex<Option<Arc<YachBackend>>>>,
    roots: Arc<Mutex<Option<Roots>>>,
}

impl MobileSession {
    fn new(context: Context, ui: Weak<MobileApp>) -> Self {
        Self {
            context,
            ui,
            backend: Arc::new(Mutex::new(None)),
            roots: Arc::new(Mutex::new(None)),
        }
    }

    fn progress(&self, step: f32, label: &'static str) {
        let _ = self.ui.upgrade_in_event_loop(move |app| {
            set_screen(&app, Screen::Startup);
            app.set_fill(step / 5.0);
            app.set_progress_message(label.into());
        });
    }

    /// Starts a backend after resolving roots and recovering any staged adoption.
    pub(crate) async fn start(&self) -> Result<(), YachError> {
        let result = self.start_inner().await;
        if let Err(error) = &result {
            tracing::error!(%error, "Mobile startup failed");
            let _ = self.ui.upgrade_in_event_loop(|app| {
                set_screen(&app, Screen::Failure);
                app.set_failure_message(labels::START_FAILED.into());
            });
        }
        result
    }

    async fn start_inner(&self) -> Result<(), YachError> {
        let mut backend = self.backend.lock().await;
        if backend.is_some() {
            return Ok(());
        }
        self.progress(0.0, labels::ROOTS);
        let roots = Roots::resolve(&self.context)?;
        self.progress(1.0, labels::LOGGING);
        static LOGGING: OnceLock<Result<(), String>> = OnceLock::new();
        if let Err(error) = LOGGING.get_or_init(|| {
            tracing_subscriber::fmt()
                .try_init()
                .map_err(|error| error.to_string())
        }) {
            return Err(Error::other(error.clone()).into());
        }
        self.progress(2.0, labels::STORE);
        let store = platform::store()?;
        *self.roots.lock().await = Some(roots.clone());
        self.progress(3.0, labels::RECOVERY);
        recover_pending_adoption_with_store(&roots.data, Some(Arc::clone(&store))).await?;
        self.progress(4.0, labels::BACKEND);
        let (discuss_stream_tx, mut discuss_stream_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
        tokio::spawn(async move { while discuss_stream_rx.recv().await.is_some() {} });
        let (debate_stream_tx, mut debate_stream_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
        tokio::spawn(async move { while debate_stream_rx.recv().await.is_some() {} });
        let mut app = YachBackend::new(YachStartOptions {
            config_dir: roots.config,
            data_dir: roots.data,
            cache_dir: roots.cache,
            credential_store: Some(store),
            harness: YachHarnessPlug {
                discuss_stream_tx,
                debate_stream_tx,
            },
        })
        .await?;
        let registration = SectionRegistration::new::<MobilePreferences>(MOBILE_PREFERENCES_SECTION)?;
        if let Err(error) = app
            .config_registration_service()
            .register_section(RegisterSectionInput { registration })
            .await
        {
            tracing::warn!(%error, "Could not register mobile viewing preferences");
        }
        if let Err(error) = app.start().await {
            if let Err(stop_error) = app.shutdown().await {
                tracing::error!(%stop_error, "Mobile startup cleanup failed");
            }
            return Err(error);
        }
        *backend = Some(Arc::new(app));
        self.progress(5.0, labels::READY);
        Ok(())
    }

    /// Returns the running backend for the mobile controller.
    pub(crate) async fn backend(&self) -> Option<Arc<YachBackend>> {
        self.backend.lock().await.clone()
    }

    /// Returns the resolved data root for pairing handoff state.
    pub(crate) async fn data_dir(&self) -> Option<PathBuf> {
        self.roots
            .lock()
            .await
            .as_ref()
            .map(|roots| roots.data.clone())
    }

    /// Stops and clears the current backend, if one exists.
    pub(crate) async fn stop(&self) -> Result<(), YachError> {
        let mut backend = self.backend.lock().await;
        if let Some(app) = backend.take() {
            app.shutdown().await?;
        }
        Ok(())
    }
}

fn run(context: Context) -> Result<(), PlatformError> {
    let runtime = Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| PlatformError::Other(error.to_string()))?;
    let app = MobileApp::new()?;
    #[cfg(target_os = "android")]
    platform::bind_back_navigation(&context, &app);
    set_screen(&app, Screen::Startup);
    let session = MobileSession::new(context, app.as_weak());
    let app_run = app_run::AppRun::new();
    let close_run = app_run.clone();
    let shutdown_session = session.clone();
    let close_session = shutdown_session.clone();
    let runtime_handle = runtime.handle().clone();
    app.window().on_close_requested(move || {
        runtime_handle.block_on(close_run.close());
        if let Err(error) = runtime_handle.block_on(close_session.stop()) {
            tracing::error!(%error, "Mobile shutdown failed");
        }
        CloseRequestResponse::HideWindow
    });
    let controller = controller::start(&app, session, runtime.handle(), app_run.clone());
    let outcome = app.run();
    controller.abort();
    runtime.block_on(app_run.close());
    if let Err(error) = runtime.block_on(shutdown_session.stop()) {
        tracing::error!(%error, "Mobile shutdown failed");
    }
    outcome
}

#[cfg(target_os = "ios")]
pub(super) fn main() -> Result<(), PlatformError> {
    run(Context)
}

#[cfg(target_os = "android")]
pub(super) fn run_android(app: AndroidApp) -> Result<(), PlatformError> {
    run(app)
}
