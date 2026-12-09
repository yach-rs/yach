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

.PHONY: build_linux_production package_linux sign_linux_desktop package_macos package_android package_android_bundle package_ios
.PHONY: deploy_linux_repositories prep_release release
LINUX_PACKAGING_DIR := pkg/poseidon/packaging/linux
MACOS_PACKAGING_DIR := pkg/poseidon/packaging/macos

LINUX_DESKTOP_ENV = direnv exec $(LINUX_PACKAGING_DIR)/desktop
ANDROID_DESKTOP_ENV = direnv exec $(LINUX_PACKAGING_DIR)/android
IOS_ENV = direnv exec $(MACOS_PACKAGING_DIR)/ios

build_linux_production:
	$(MAKE) build_desktop DESKTOP_ENV= DESKTOP_TARGET=x86_64-unknown-linux-gnu

package_linux:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/package-desktop.sh

sign_linux_desktop:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/sign-desktop.sh

deploy_linux_repositories:
	$(LINUX_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/deploy-repositories.sh

package_macos:
	$(DESKTOP_ENV) bash $(MACOS_PACKAGING_DIR)/desktop/package-desktop.sh

package_android:
	$(ANDROID_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/android/package-android.sh

package_android_bundle:
	$(ANDROID_DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/android/package-android.sh bundle

package_ios:
	$(IOS_ENV) bash $(MACOS_PACKAGING_DIR)/ios/package-ios.sh

prep_release:
	$(DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/release.sh prep_release

release:
	$(DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/release.sh release

.PHONY: qa-start qa-stop qa-move qa-click qa-key qa-type qa-capture qa-showcase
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

qa-capture:
	$(QA) capture $(if $(LABEL),--label "$(LABEL)") $(if $(DELAY),--delay-ms "$(DELAY)")

qa-showcase:
	$(DESKTOP_ENV) bash $(LINUX_PACKAGING_DIR)/desktop/qa-showcase.sh
