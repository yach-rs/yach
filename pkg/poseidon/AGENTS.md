# Poseidon — Application Entry and Runtime

Owns the `yach` binary entry, desktop lifecycle, configuration-directory setup, logging and infrastructure in `src/desktop/`, and the mobile entry in `src/mobile/`. Desktop process lifecycle is in [`src/desktop/application.rs`](src/desktop/application.rs); backend composition is in [`../hades/src/app.rs`](../hades/src/app.rs); GPUI event-loop/window ownership is in [`../zeus/src/app.rs`](../zeus/src/app.rs). Do not create a second runtime manager.

## Execution and lifecycle

- Use one multithreaded Tokio runtime for all backend execution. GPUI runs on the main thread and observes typed services/broadcasts; never add a frontend RPC layer or another Tokio runtime.
- Preserve parser/help/version-before-startup behavior and the single lifecycle path for GUI, daemon, and machine commands.
- Startup canonicalizes the data root and claims it through `YachInstance` before constructing the backend. A GUI launch on an owned data root activates the existing window and exits; a daemon launch exits; a machine command rejects the owned root. Different data roots run independently.
- Keep the platform instance mechanisms: Linux D-Bus, macOS owner-locked socket, Windows mutex/native activation. Forward only activation, never credentials or arbitrary bus operations. Release ownership after backend shutdown.
- Retain the Tokio entry guard for the selected operation and drop it before cleanup. Never use `let _ = executor.enter()`.
- Preserve operation-error precedence and panic cleanup: stop the backend and bridges before returning/resuming; a later cleanup error must not replace the original failure/panic. Keep bridge receivers alive through backend shutdown, then stop the bridge tasks.
- `shutdown.rs` owns the one retained shutdown notification: Unix INT/TERM/HUP/QUIT; Windows interrupt/break/close/logoff/shutdown. Do not install additional listeners in CLI/views. KILL/STOP cannot be trapped.
- Never wait indefinitely on uncancellable stdin reads while releasing Tokio.
- `src/desktop/tray.rs` owns the tray icon, embedded `pkg/content/logos/yach_tray.png` art, menu construction, and bounded typed desktop-action callbacks. Zeus retains the tray through `TrayControls` and the `MakeTray` closure in `WindowRunOptions`; native worker callbacks never mutate GPUI directly.

## Configuration and logs

- On macOS desktop, configuration and durable data (`yach.db`, Discuss, job records, archives, vault indexes, logs) both default to `~/Library/Application Support/yach/`. On other desktop platforms, the defaults are `<OS config dir>/yach/` and `<OS data dir>/me.yach/`, respectively. `--config`/`YACH_CONFIG` overrides only configuration; `--data-dir` overrides only data. Disposable cache uses `<OS cache dir>/me.yach/`. Do not move existing files automatically.
- `--log-file` writes daily-rotated files `<data_dir>/logs/yach.log.<date>`, keeping seven. `yach qa` defaults to its own per-session data root; an explicit `--data-dir` wins, and pointing it at a real profile gives no isolation.
- Backend boot passes `config_dir`, `data_dir` and `cache_dir` in `BootDirectories` (see [`app.rs`](../hades/src/app.rs)). Each store opens the root its owning domain was given: Config sections under `config_dir`; `yach.db`, Discuss, job records, archives and vault indexes under `data_dir`. Built-in agent repositories live under `data_dir/agents` and are not cache. Check the owning domain before moving a store, because moving one changes its path.
- Register typed Config sections before backend startup. Backend sections live in `hades/src/utils/config.rs` and desktop settings in `zeus/src/settings.rs`. Persist preferences through Config, never parallel files or a frontend RPC context.
- Install stdout tracing once before backend startup for all modes. Preserve INFO/verbose DEBUG and relevant dependency filters; do not add a second logger.
- Use the shared `utils/error.rs::YachError` and typed conversions, not a new infrastructure-wide error enum.
- Each crate owns its display text catalog; Poseidon CLI text lives in `src/desktop/cli_labels.rs`. Keep machine names, socket paths, protocol identifiers, and configuration keys stable and non-translatable.
- Validation gate: `direnv exec . make zedy` (runs fmt, check, lint, test, build). Use Makefile targets only, never bare `cargo` commands; see the [root rules](../../AGENTS.md).

## Mobile entry and packaging

- `src/main.rs` routes by target: iOS calls `mobile::main`; Android uses the cdylib's `android_main` in `src/lib.rs`, which calls `mobile::run_android`. Desktop code is not compiled for either target.
- Mobile startup order is fixed: resolve platform roots, install logging once, open the platform credential store, recover any staged adoption with that store, then construct and start the backend with the same store injected as `credential_store`. Shut the backend down if its start fails.
- Android exits after staged adoption and the user relaunches. iOS restarts the backend in-process. Do not add a second restart path.
- One `PipeBridge` consumer is active per backend's `MachinePeerServices`. Desktop installs it in `desktop/application.rs`; mobile installs it in `mobile/controller.rs`, and installs again after an iOS in-process backend restart creates a new backend. Registering replaces the previous consumer.
- The scanner stays platform-native: Google Code Scanner on Android and VisionKit on iOS. Yach never decodes camera frames.
- Android and iOS keep feature parity. Native code lives beside each package: the Java sources under `packaging/linux/android/`, and the Swift `YachBridge` framework under `packaging/macos/ios/Bridge/` (scanner, image picker, notifications). Rust reaches Java through JNI and Swift through the `yach_ios_*` C symbols; `mobile/bridges/` and `mobile/notifications/` hold one file per platform behind shared types. Xcode builds and embeds the framework, and `build.rs` links the executable against it. A feature added to one platform needs its peer on the other.
- Mobile packaging uses `make package_android` and `make package_ios`. The iOS target uses the `ios` direnv shell for XcodeGen and Rust's `aarch64-apple-ios` target; Xcode and its SDK come from the Mac. For signed export, configure signing and supply `IOS_EXPORT_OPTIONS_PLIST`; `IOS_DEVELOPMENT_TEAM` can select the signing team. Xcode exports the IPA under `target/ios/export/`. CI passes `IOS_ARCHIVE_ONLY=1` for an unsigned `.xcarchive` until signing is configured. `make zedy` builds neither package. Operator steps and the APK path are in the [README Android package section](../../README.md#android-package).
- Android chain: `make build_android` then `make package_android`, both through the direnv environment in `packaging/linux/android/`. The directory's `.envrc` selects the root flake's `android` devShell. The scripts require `cargo-ndk` and `gradle` on `PATH` and `ANDROID_HOME` set.
- `build-android.sh` clears `packaging/linux/android/app/src/main/jniLibs/arm64-v8a`, builds `libposeidon.so` for `arm64-v8a` with `cargo ndk` in release mode (`CARGO_PROFILE_RELEASE_STRIP=symbols`), and checks 16 KB ELF segment alignment. `package-android.sh` then runs `gradle` directly (no wrapper) with `:app:assembleDebug` against that library; release CI builds the library once and packages the APK and the Play bundle from it. The debug APK therefore packages the release native library. AndroidX is enabled by the script (`android.useAndroidX=true`), not in the Gradle files, because the `play-services-code-scanner` dependency in `packaging/linux/android/app/build.gradle.kts` brings AndroidX dependencies.
- The flake's `android` shell provides SDK platform 37, Gradle 9, and Build Tools 36.0.0 for AGP 9.2. Its `GRADLE_OPTS` points `android.aapt2FromMavenOverride` at the Nix SDK's `aapt2`. Keep these versions aligned. `make package_android_bundle` uses the same native library and runs `:app:bundleRelease`, deriving the Play version code from `YACH_PACKAGE_VERSION`. `make sign_aab` signs it with the upload key; CI's `distribute-play` job uploads it.
- Generated and ignored paths: `jniLibs/` (`.gitignore`), `android/.gradle/`, `android/local.properties`, and `build/` folders. `make clean_mobile_android` (also run by `make clean`) removes `android/app/build`, `android/build` and `android/.gradle`. It does not remove `jniLibs/arm64-v8a`, which `build-android.sh` clears on each run.
- Mobile sources compile only for their targets, so desktop `make test` does not run their tests. Evidence limits are in [machine pairing](../../docs/engineering/architecture/machine-pairing-and-removal.md#mobile-pairing-and-connectivity-proof).

## CLI

- `cli.rs` owns parsing and machine commands; executor/backend lifetime remains in `application.rs`. Parse before startup: help, `--version`, and `version` do not construct the backend.
- Preserve GUI default, daemon, version, and machine invite/accept commands and existing flags/environment keys. `--version` and `version` share the Cargo/vergen formatter; no runtime Git subprocesses or second version source.
- Machine commands authenticate before offering trust. Invitations last 15 minutes; only case-insensitive `y` accepts. Never automatically trust a discovered peer or bypass confirmation on cancellation.
- Observe the shared shutdown notification, never a CLI-local signal listener. Do not log invitation credentials except explicitly requested invitation output.
- Yach-owned help/about text, version wording, confirmations, and command output come from `src/desktop/cli_labels.rs`. Explicit Clap help/about values reference the catalog, not doc comments as the runtime source. Command/flag/environment names and the accepted `y` token are non-translatable contracts.
- `yach qa` exists only with the `qa` feature (`make build`, never `make build_prod`). `main.rs` dispatches it before startup like `version`; only its hidden `session` child starts the runtime, through the shared `application.rs::run_application` with `LaunchKind::Command`. Its arguments and text live in `src/desktop/qa/`.
- Return typed failures through the common `YachError` boundary. CLI help/version smoke checks do not establish pairing or window correctness.

Follow [root rules](../../AGENTS.md) and [security standards](../../docs/engineering/standards/security.md). Ordinary tests must not use real keyrings, user directories, or peers; preserve subprocess isolation for OS signals and instance ownership.
