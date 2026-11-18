.PHONY: zedy lint test build
clean:
	direnv exec . cargo clean --profile=dev

fmt:
	direnv exec . cargo fmt

check:
	direnv exec . cargo check

build:
	direnv exec . cargo build --profile=dev --features qa

build_prod:
	direnv exec . cargo build --profile=release

lint:
	direnv exec . cargo clippy -- --deny warnings

test:
	direnv exec . cargo test

test_ci:
	direnv exec . cargo test --no-default-features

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
