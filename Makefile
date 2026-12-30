.PHONY: fmt check lint build build_desktop build_mobile test test_ci zedy clean clean_android
DESKTOP_ENV ?= direnv exec .

fmt:
	$(DESKTOP_ENV) cargo fmt --all
	$(DESKTOP_ENV) slint-lsp format --inline pkg/uranus/ui/**/*.slint

check:
	$(DESKTOP_ENV) cargo check --workspace

lint:
	$(DESKTOP_ENV) cargo clippy --workspace -- --deny warnings

build:
	$(DESKTOP_ENV) cargo build --features=poseidon/qa,poseidon/profiler --profile=dev

build_desktop:
	$(DESKTOP_ENV) cargo build --locked --package=poseidon --bin=yach --profile=release $(if $(DESKTOP_TARGET),--target=$(DESKTOP_TARGET))

build_mobile:
	$(DESKTOP_ENV) cargo build --package=uranus --profile=release

test:
	$(DESKTOP_ENV) cargo test --workspace

test_ci:
	$(DESKTOP_ENV) cargo test --workspace --no-default-features

zedy:
	$(MAKE) fmt
	$(MAKE) check
	$(MAKE) lint
	$(MAKE) test
	$(MAKE) build

clean:
	direnv exec . cargo clean --profile=dev
	$(MAKE) clean_android

clean_android:
	rm --recursive --force pkg/poseidon/packaging/linux/android/app/build
	rm --recursive --force pkg/poseidon/packaging/linux/android/build
	rm --recursive --force pkg/poseidon/packaging/linux/android/.gradle

.PHONY: build_linux_production package_deb package_rpm sign_rpm package_appimage package_flatpak package_snap package_aur
.PHONY: package_dmg package_windows_installer package_winget package_chocolatey package_android build_android package_android_bundle sign_aab package_ios
.PHONY: distribute_apt distribute_dnf distribute_aur prep_release release
LINUX_PACKAGING_DIR := pkg/poseidon/packaging/linux
MACOS_PACKAGING_DIR := pkg/poseidon/packaging/macos
WINDOWS_PACKAGING_DIR := pkg/poseidon/packaging/windows

LINUX_DESKTOP_ENV = direnv exec $(LINUX_PACKAGING_DIR)/desktop
ANDROID_DESKTOP_ENV = direnv exec $(LINUX_PACKAGING_DIR)/android
IOS_ENV = direnv exec $(MACOS_PACKAGING_DIR)/ios

build_linux_production:
	$(MAKE) build_desktop DESKTOP_ENV= DESKTOP_TARGET=x86_64-unknown-linux-gnu

package_deb:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/package-deb.sh

package_rpm:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/package-rpm.sh

sign_rpm:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/sign-rpm.sh

package_appimage:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/package-appimage.sh

package_flatpak:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/package-flatpak.sh

package_snap:
	bash $(LINUX_PACKAGING_DIR)/desktop/package-snap.sh

package_aur:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/package-aur.sh

distribute_apt:
	bash $(LINUX_PACKAGING_DIR)/desktop/distribute-apt.sh

distribute_dnf:
	bash $(LINUX_PACKAGING_DIR)/desktop/distribute-dnf.sh

distribute_aur:
	bash $(LINUX_PACKAGING_DIR)/desktop/distribute-aur.sh

package_dmg:
	$(DESKTOP_ENV) bash $(MACOS_PACKAGING_DIR)/desktop/package-desktop.sh

package_windows_installer:
	pwsh -NoProfile -File $(WINDOWS_PACKAGING_DIR)/package-installer.ps1

package_winget:
	pwsh -NoProfile -File $(WINDOWS_PACKAGING_DIR)/package-winget.ps1

package_chocolatey:
	pwsh -NoProfile -File $(WINDOWS_PACKAGING_DIR)/package-chocolatey.ps1

build_android:
	$(ANDROID_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/android/build-android.sh

package_android:
	$(ANDROID_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/android/package-android.sh

package_android_bundle:
	$(ANDROID_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/android/package-android.sh bundle

sign_aab:
	$(ANDROID_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/android/sign-aab.sh

package_ios:
	$(IOS_ENV) bash $(MACOS_PACKAGING_DIR)/ios/package-ios.sh

prep_release:
	$(DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/release.sh prep_release

release:
	$(DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/release.sh release

.PHONY: qa-start qa-stop qa-move qa-click qa-key qa-type qa-wait qa-capture qa-record-start qa-record-stop qa-showcase qa-clips
QA = $(DESKTOP_ENV) target/debug/yach qa --session "$(SESSION_DIR)"

qa-start:
	$(QA) start $(if $(WIDTH),--width "$(WIDTH)") $(if $(HEIGHT),--height "$(HEIGHT)") $(if $(PROFILE),--profile "$(PROFILE)")

qa-stop:
	$(QA) stop

qa-move:
	$(QA) move "$(X)" "$(Y)"

qa-click:
	$(QA) click "$(X)" "$(Y)" $(if $(BUTTON),--button "$(BUTTON)")

qa-key:
	$(QA) key "$(KEYS)"

qa-type:
	$(QA) type "$(TEXT)"

qa-wait:
	$(QA) wait --ms "$(MS)"

qa-capture:
	$(QA) capture $(if $(LABEL),--label "$(LABEL)") $(if $(DELAY),--delay-ms "$(DELAY)")

qa-record-start:
	$(QA) record-start $(if $(LABEL),--label "$(LABEL)") $(if $(OUTPUT),--output "$(OUTPUT)") $(if $(FPS),--fps "$(FPS)")

qa-record-stop:
	$(QA) record-stop

qa-showcase:
	$(DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/qa-showcase.sh

qa-clips:
	$(DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/qa-clips.sh

.PHONY: marketing_strategy_pdf build_site
marketing_strategy_pdf:
	$(DESKTOP_ENV) node docs/marketing/strategy/builder/build.mjs

SEITE ?= $(or $(shell command -v seite 2>/dev/null),$(HOME)/.cargo/bin/seite)

build_site:
	$(SEITE) build
	$(DESKTOP_ENV) node docs/site/full-feeds.mjs
