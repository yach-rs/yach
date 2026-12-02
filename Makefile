.PHONY: fmt check lint build build_desktop build_mobile_base build_mobile_ios build_mobile_android test test_ci zedy

fmt:
	direnv exec . cargo fmt --all
	direnv exec . slint-lsp format --inline pkg/uranus/ui/**/*.slint

check:
	direnv exec . cargo check --workspace

lint:
	direnv exec . cargo clippy --workspace -- --deny warnings

build:
	direnv exec . cargo build --features=poseidon/qa,poseidon/profiler --profile=dev

build_desktop:
	direnv exec . cargo build --profile=release

build_mobile_base:
	direnv exec . cargo build --package=uranus --profile=release

build_mobile_ios:
	direnv exec . cargo build --package=poseidon --target aarch64-apple-ios --bin yach $(if $(filter release,$(IOS_PROFILE)),--release)

build_mobile_android:
	direnv exec ./pkg/poseidon/packaging/linux ./pkg/poseidon/packaging/linux/scripts/build_android.sh

test:
	direnv exec . cargo test --workspace

test_ci:
	direnv exec . cargo test --workspace --no-default-features

zedy:
	$(MAKE) fmt
	$(MAKE) check
	$(MAKE) lint
	$(MAKE) test
	$(MAKE) build

.PHONY: clean clean_mobile_android

clean_mobile_android:
	rm --recursive --force pkg/poseidon/packaging/linux/android/app/build
	rm --recursive --force pkg/poseidon/packaging/linux/android/build
	rm --recursive --force pkg/poseidon/packaging/linux/android/.gradle

clean:
	$(MAKE) clean_mobile_android
	direnv exec . cargo clean --profile=dev

.PHONY: qa-start qa-stop qa-move qa-click qa-key qa-type qa-capture
QA = direnv exec . target/debug/yach qa --session "$(SESSION_DIR)"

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
