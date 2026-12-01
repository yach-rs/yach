.PHONY: zedy lint test build
clean:
	direnv exec . cargo clean --profile=dev

fmt:
	direnv exec . cargo fmt --all

check:
	direnv exec . cargo check --workspace

build:
	direnv exec . cargo build --features=poseidon/qa,poseidon/profiler --profile=dev

build_mobile:
	direnv exec . cargo build --package=uranus --profile=release

.PHONY: build_mobile_ios build_mobile_android

build_mobile_ios:
	direnv exec . cargo build --package=poseidon --target aarch64-apple-ios --bin yach $(if $(filter release,$(IOS_PROFILE)),--release)

build_mobile_android:
	direnv exec . cargo ndk -t arm64-v8a -o pkg/poseidon/mobile/android/app/src/main/jniLibs build -p poseidon --lib

build_desktop:
	direnv exec . cargo build --profile=release

lint:
	direnv exec . cargo clippy --workspace -- --deny warnings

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

QA = direnv exec . target/debug/yach qa --session "$(SESSION_DIR)"

.PHONY: qa-start qa-stop qa-move qa-click qa-key qa-type qa-capture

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
