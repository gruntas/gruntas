# The leading v comes off, because the release drops it and npm will not take it.
# A checkout and a release should not disagree about what version this is.
VERSION ?= $(shell git describe --tags --always --dirty 2>/dev/null | sed 's/^v//' || echo dev)

.PHONY: build test test-build test-run test-doc lint lint-lean lint-sessions lint-harness check check-build check-run quick-check signoff install dev mock clean dist release-check golden golden-build golden-device golden-full golden-run golden-update bin/devregistry schema codex-schema codex-schema-update lean-deps core-wasm wasm-test wasm-pkg wasm-check wasm-typings keys-test keys-e2e keys-unit ring-test ring-typecheck name-sweep bench pi-test pi-bundle seams-release-test changelog-test

build: ## Build target/release/gruntas (the full build) and gruntas-mcp
	GRUNTAS_VERSION=$(VERSION) cargo build --release -p gruntas --features harness

# With `harness`, which implies `sessions`: every test either build runs.
# nextest runs no doctests, so cargo test runs those. CI sets
# NEXTEST_PROFILE=ci, which retries a flaky test instead of failing the job.
# nextest gives each test a scratch GRUNTAS_HOME (.config/nextest.toml); the
# doctests get the same one here. `check` builds the tests with everything
# else and runs them after (`check-run`).
NEXTEST := cargo nextest run --workspace --exclude gruntas-golden --features gruntas/harness

test: test-build test-doc test-run ## The unit and integration tests

test-build:
	$(NEXTEST) --no-run

test-run:
	$(NEXTEST)

test-doc:
	GRUNTAS_HOME=$(CURDIR)/target/gruntas-test-home cargo test --doc --workspace --exclude gruntas-golden --features gruntas/harness

# Both builds: the agent build (no sessions) is the one a container compiles
# from source, and a cfg that only one of them sees is a lint only one catches.
# cognitive_complexity sits in clippy's nursery group, which is off by default,
# so it is named here; clippy.toml sets the ceiling it holds a function to.
# Each feature set has a target directory of its own, so `make -j` runs the
# three at once (one directory is one cargo at a time) and none undoes
# another's build.
CLIPPY := cargo clippy --workspace --all-targets
CLIPPY_DENY := -- -D warnings -D clippy::cognitive_complexity

lint: lint-lean lint-sessions lint-harness

lint-lean:
	CARGO_TARGET_DIR=$(CURDIR)/target/lint-lean $(CLIPPY) $(CLIPPY_DENY)

lint-sessions:
	CARGO_TARGET_DIR=$(CURDIR)/target/lint-sessions $(CLIPPY) --features gruntas/sessions $(CLIPPY_DENY)

lint-harness:
	CARGO_TARGET_DIR=$(CURDIR)/target/lint-harness $(CLIPPY) --features gruntas/harness $(CLIPPY_DENY)

# Two phases. Everything that compiles runs at once: the lints, the test
# builds and the doctests, the golden builds. The release builds end in one
# single-threaded LTO link each, which the rest fills the cores around. The
# tests then run on a machine doing nothing else, as they always have: the
# no-lag tests measure time (.config/nextest.toml). One -j for all of it:
# make hands its job slots to every cargo below (the jobserver), so the
# builds share the cores instead of each taking them all.
CHECK_JOBS ?= $(shell nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)
# Each build's output kept together, where make can: --output-sync is GNU
# make 4's, and macOS ships 3.81, which refuses it and runs nothing.
OUTPUT_SYNC := $(if $(filter 3.%,$(MAKE_VERSION)),,--output-sync=target)

check: ## Everything CI runs
	$(MAKE) -j$(CHECK_JOBS) $(OUTPUT_SYNC) check-build
	$(MAKE) check-run

check-build: lint lean-deps core-wasm name-sweep test-build test-doc golden-build pi-test keys-unit ring-test seams-release-test changelog-test

check-run: golden-run test-run

# R-AUP-21: auto-upgrade's test seams in a build like a release's, with no
# debug assertions, where the environment must choose none of them. The
# quick profile is the release one without its LTO, in a target directory
# of its own so it undoes no other build.
seams-release-test: ## Auto-upgrade's seam tests in a build without debug assertions
	CARGO_TARGET_DIR=$(CURDIR)/target/seams-release cargo test --profile quick -p gruntas-api --lib autoupgrade::seams

# The edit loop, not a gate: the harness build's lint, then the tests of the
# crates this branch changed and of the crates that depend on them
# (scripts/affected.sh), leaving out the one that takes a minute or more
# (.config/nextest.toml). The lint and the build are `check`'s, so each
# reuses the other's. No golden cases: `make golden` runs them in about half
# a minute. `make signoff` is still what a pull request needs.
quick-check: lint-harness ## Lint and the affected tests, in a minute or two
	$(NEXTEST) --profile quick --no-tests=pass -E "$$(scripts/affected.sh)"

# gh-signoff (github.com/basecamp/gh-signoff): `make check` on this machine,
# then a green `signoff` status on the commit, which is what a pull request
# needs to merge instead of a queue for CI runners. The status names a commit,
# so the tree has to be clean, and the commit pushed by the time it is posted.
# The ci profile retries a flaky test the way CI would.
signoff: ## Run `make check` here and sign off on the commit
	@gh signoff --help >/dev/null 2>&1 || { echo "gh extension install basecamp/gh-signoff" >&2; exit 1; }
	@test -z "$$(git status --porcelain)" || { echo "signoff names a commit: commit or stash first" >&2; exit 1; }
	sha=$$(git rev-parse HEAD) && NEXTEST_PROFILE=ci $(MAKE) check && \
		{ gh signoff --commit "$$sha" || { echo "push, then: gh signoff --commit $$sha" >&2; exit 1; }; }

# The pi extension's tests (npm/pi), on node's own runner, which strips the
# types: node 22.18 or later, as mise.toml pins.
# The bundle check fails when npm/pi/carried/gruntas.js, which the full build
# embeds, is stale against the source; `make pi-bundle` rebuilds it.
pi-test: ## The @gruntas/pi extension's tests, and its carried bundle current
	node --test npm/pi/src/gruntas.test.ts npm/pi/src/gate.test.ts npm/pi/src/inbox.test.ts npm/pi/src/loader.test.ts npm/pi/src/claude/claude.test.ts npm/pi/src/claude/rollover.test.ts npm/pi/src/claude/picker.test.ts
	node npm/pi/bundle.mjs --check

# The carried pi extension: npm/pi bundled into one file (npm/pi/bundle.mjs),
# from the exact dependencies npm/pi/package-lock.json pins. Commit the result.
pi-bundle: ## Rebuild npm/pi/carried/gruntas.js
	cd npm/pi && npm ci --no-audit --no-fund
	node npm/pi/bundle.mjs

# R-PKG-2: the agent build links exactly the crates crates/gruntas/lean-deps.txt lists, on every target.
lean-deps: ## Hold the agent build to its dependency list
	scripts/lean_deps_check.sh

# BRD-1: the crypto core builds for the browser (wasm32-unknown-unknown),
# with no networking, libc or home directory of its own; getrandom's wasm_js
# backend is its randomness there (crates/gruntas-core/Cargo.toml). A build
# directory of its own, as the lints have, so `make -j` runs it beside them.
# `rustup target add wasm32-unknown-unknown` once, if mise has not.
core-wasm: ## Build the crypto core, and the browser device's module over it, for wasm32-unknown-unknown
	CARGO_TARGET_DIR=$(CURDIR)/target/core-wasm cargo build --locked -p gruntas-core -p gruntas-wasm --target wasm32-unknown-unknown

# BRD-2: the browser device's module (crates/gruntas-wasm) and the core's own
# vectors (RFC 9180, the SPAKE2 ones, the pairing payload, the approval
# signature's), run in WebAssembly under wasm-bindgen-test, in node. Needs wasm-bindgen's CLI at the version
# Cargo.lock names (`cargo install wasm-bindgen-cli --version … --locked`);
# CI's `browser-device-module` job runs this and `wasm-check`, not `make check`.
wasm-test: ## Run the browser device's module and the core's vectors in WebAssembly
	CARGO_TARGET_DIR=$(CURDIR)/target/core-wasm CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
		cargo test --locked --target wasm32-unknown-unknown -p gruntas-wasm --test wasm -p gruntas-core --test rfc9180 --test pairing --test pairing_code --test pairing_payload --test store --test approval --test add_machine --test people_list --test project_entries --test enrol --test project --test machine_names --test add_link --test logins

wasm-pkg: ## The module and its JavaScript glue, in target/wasm-pkg
	scripts/wasm_pkg.sh

# The module exports exactly BRD-2's operations, and the key origin's
# TypeScript (crates/gruntas-wasm/ts) type-checks against the generated
# declarations it keeps a copy of. TSC names another compiler.
TSC ?= npx --yes -p typescript@6.0.3 tsc
wasm-check: wasm-pkg ## Hold the built module to BRD-2's exports, and the TypeScript to its declarations
	node scripts/check_wasm.mjs
	$(TSC) -p crates/gruntas-wasm/ts

wasm-typings: wasm-pkg ## Regenerate crates/gruntas-wasm/ts/gruntas_wasm.d.ts
	UPDATE=1 node scripts/check_wasm.mjs

# BRD-5: the key origin's site (web/keys): its TypeScript against the
# module's declarations, then its browser tests, in Chromium with the virtual
# authenticator, over the module `wasm-pkg` builds. CHROME names the browser
# (CI's is the runner's Chrome); without it, Playwright's own, which
# `cd web/keys && npx playwright-core install chromium` downloads.
keys-test: wasm-pkg ## Type-check and test the key origin's site in a browser
	cd web/keys && npm ci --no-audit --no-fund && npm run typecheck && npm test

# BRD-5, BRD-7, BRD-10: a browser pairs against a real `gruntas devices add`
# and the stand-in registry, unlocks, opens a board, seals a ping and opens
# its answer; a wrong code ends the pairing. The machine on the other side is
# crates/gruntas/examples/browser_world.rs. Heavier than `keys-test` (it builds
# the full gruntas), so it is its own job in CI, and not part of `make check`.
keys-e2e: wasm-pkg ## A browser pairs against `gruntas devices add`, end to end
	cargo build --locked -p gruntas --features harness --bin gruntas --example browser_world
	cd web/keys && npm ci --no-audit --no-fund && npm run e2e

# BRD-4, D11: the key frame, the confirmation popup and the headers files,
# on node's own runner against a worker double: no module and no browser,
# so `make check` runs them too. `keys-test` type-checks them with the rest.
keys-unit: ## The key frame's, the confirmation popup's and the headers' tests
	node --test $(wildcard web/keys/src/*.test.ts web/keys/src/*/*.test.ts)

# D3, R-TG-1: the ring relay (web/ring) against a fake Bot API, and the
# release's bundle of it held to its SHA-256, on node's own runner with
# nothing installed, so `make check` runs them. CI's ring-relay job runs
# this and `ring-typecheck`.
ring-test: ## The ring relay's tests, and its release bundle against its hash
	node --test web/ring/src/relay.test.ts web/ring/test/bundle.test.mjs

ring-typecheck: ## Type-check the ring relay
	$(TSC) -p web/ring

# DC06: the changelog fragments' names, and assembling them into a section
# dist.sh's notes and security marker read as before.
changelog-test: ## Check changelog fragments and the assembler
	scripts/changelog.sh check
	scripts/changelog_test.sh

# R-REN-13: every use of the old name is on scripts/name_sweep.allow, with why.
name-sweep: ## Fail on the old product name outside its allowlist
	scripts/name_sweep.sh

# R-PERF-7: every number in crates/gruntas-bench/budgets.toml, measured on the
# release profile and failed on the first one broken. The same table CI prints
# in the job summary. Both builds are stamped with one version so a size is
# the code's, not the length of `git describe`; each is copied out before the
# next overwrites target/release/gruntas (rm first, for the macOS inode reason
# at bin/devregistry below).
BENCH_DIR := target/bench
BENCH_VERSION := 0.0.0-bench

bench: ## Hold the release builds to the performance and size budgets
	GRUNTAS_VERSION=$(BENCH_VERSION) cargo build --release --locked -p gruntas --bin gruntas
	mkdir -p $(BENCH_DIR) && rm -f $(BENCH_DIR)/gruntas-lean && cp target/release/gruntas $(BENCH_DIR)/gruntas-lean
	GRUNTAS_VERSION=$(BENCH_VERSION) cargo build --release --locked -p gruntas --bin gruntas --features harness
	rm -f $(BENCH_DIR)/gruntas-full && cp target/release/gruntas $(BENCH_DIR)/gruntas-full
	cargo run --profile bench-tool --locked -p gruntas-bench -- --budgets crates/gruntas-bench/budgets.toml \
		--lean $(BENCH_DIR)/gruntas-lean --full $(BENCH_DIR)/gruntas-full --work $(BENCH_DIR)/work $(BENCH_FLAGS)
	# R-LAG-2/3/9's load with the flood unpaced, which only an optimized
	# daemon is held to (tests/daemon_ws.rs says why).
	cargo test --release --locked -p gruntas-harness --test daemon_ws r_lag_2_r_lag_3
	# R-LAG-9 with fifty sessions bridged by the automatic sync's supervisor:
	# the daemon's thread on time and the lease calls under the registry's
	# ceilings, over 75 seconds (tests/sync_attach.rs).
	cargo test --release --locked -p gruntas-harness --test sync_attach r_lag_9_fifty_auto_synced_sessions
	# R-LAG-9 with the direct listener flooded under the same-user check
	# (ticket 155): the daemon's thread on time through a turn.
	cargo test --release --locked -p gruntas-harness --test sync_attach r_net_3_a_flood_of_connections

schema: ## Regenerate the harness protocol's JSON Schema after a type change
	GRUNTAS_SCHEMA_UPDATE=1 cargo test -p gruntas-harness --test schema

# R-BACK-3: the schema of the `codex app-server` protocol gruntas drives, pinned
# for the Codex version in crates/gruntas-harness/schema/codex/VERSION. Needs
# that Codex installed (npm install -g @openai/codex@<version>), so it is CI's
# own job rather than part of `check`; `codex-schema-update` moves the pin to
# the Codex installed.
codex-schema: ## Fail when the pinned codex app-server schema is stale against the pinned Codex
	scripts/codex_schema.sh --check

codex-schema-update: ## Re-pin the codex app-server schema from the Codex installed
	scripts/codex_schema.sh --update

install: ## Install gruntas and gruntas-mcp into ~/.cargo/bin
	GRUNTAS_VERSION=$(VERSION) cargo install --locked --path crates/gruntas --features harness

# `gruntas` on the PATH as a link into this checkout's target/quick, so every
# later `make dev` (or `cargo build --profile quick -p gruntas --features
# harness`) is live at once, with no copy. The links follow the checkout
# `make dev` last ran in; `make install` puts real copies back.
DEV_BIN_DIR ?= $(HOME)/.cargo/bin

dev: ## Fast build, linked into ~/.cargo/bin: the latest gruntas from this checkout
	GRUNTAS_VERSION=$(VERSION) cargo build --profile quick -p gruntas --features harness
	mkdir -p "$(DEV_BIN_DIR)"
	for b in gruntas gruntas-mcp; do ln -sfn "$(CURDIR)/target/quick/$$b" "$(DEV_BIN_DIR)/$$b"; done
	@echo "$(DEV_BIN_DIR)/gruntas -> $(CURDIR)/target/quick/gruntas"

mock: ## Local stand-in for api.gruntas.com on :8787
	cargo run --release -p gruntas-devregistry --bin devregistry

release-check: ## Validate the release layout, the npm launchers and the installer, offline
	bash -n scripts/dist.sh
	node --check scripts/plugin_bundle.mjs
	node --check npm/cli/bin/gruntas.js
	node --check npm/mcp/bin/gruntas-mcp.js
	node --test npm/publish_test.mjs
	node scripts/descriptions_check.mjs
	scripts/journey_paths_test.sh
	# The installer downloads what this file produces, so it belongs to the
	# release pipeline rather than to `check`: it needs python3,
	# which a plain test run has no business requiring.
	scripts/install_test.sh

dist: ## The whole release, locally: every binary, the archives, the npm packages (needs zig + cargo-zigbuild, on macOS)
	scripts/dist.sh all $(VERSION)
	node npm/build.mjs

clean:
	rm -rf bin dist
	cargo clean

# The profile the golden cases and their registry are built with. The golden
# profile (Cargo.toml) is the quick build, a link of seconds where a release
# one takes minutes; a release runs full.yml with GOLDEN_PROFILE=release, so
# the build that ships is held to the cases on every platform.
GOLDEN_PROFILE ?= golden
GOLDEN_DIR := target/$(GOLDEN_PROFILE)

# The stand-in registry the golden cases run against, at the path they look
# for it. Built by no release.
bin/devregistry:
	cargo build --profile $(GOLDEN_PROFILE) -p gruntas-devregistry --bin devregistry
	# rm first: on macOS a rebuilt binary copied over the old one keeps the old
	# inode's code signature, and the kernel kills it on launch.
	mkdir -p bin && rm -f bin/devregistry && cp $(GOLDEN_DIR)/devregistry bin/devregistry

# The cases compare the version like any other output, so the build they run is
# stamped with one no release will ever carry.
GOLDEN_VERSION := 0.0.0-golden

# Two builds. The device build runs every case. The full build runs
# tests/golden/cases-full: bare `gruntas` and the full build's help, so any
# difference is a behaviour change. The full
# build has a target directory of its own, so the two build at once and
# $(GOLDEN_DIR) holds the device build `golden-update` expects. The cases'
# own test binary builds apart from `test-build`'s too, so neither waits on
# the other's lock. Both runs take gruntas-mcp from the device build.
GOLDEN_TEST := CARGO_TARGET_DIR=$(CURDIR)/target/golden-tests cargo test -p gruntas-golden
GOLDEN_FULL := target/golden-full/$(GOLDEN_PROFILE)/gruntas

golden: golden-build golden-run ## Hold the build to tests/golden/cases

golden-build: golden-device golden-full
	$(GOLDEN_TEST) --no-run

golden-device: bin/devregistry
	GRUNTAS_VERSION=$(GOLDEN_VERSION) cargo build --profile $(GOLDEN_PROFILE) -p gruntas --features sessions

golden-full:
	GRUNTAS_VERSION=$(GOLDEN_VERSION) CARGO_TARGET_DIR=$(CURDIR)/target/golden-full cargo build --profile $(GOLDEN_PROFILE) -p gruntas --features harness

golden-run:
	GRUNTAS_BIN=$(GOLDEN_DIR)/gruntas GRUNTAS_MCP_BIN=$(GOLDEN_DIR)/gruntas-mcp $(GOLDEN_TEST)
	GOLDEN_CASES=cases-full GRUNTAS_BIN=$(GOLDEN_FULL) GRUNTAS_MCP_BIN=$(GOLDEN_DIR)/gruntas-mcp $(GOLDEN_TEST)

# Re-records both case sets, lean and full, from the builds `make golden` runs.
# Re-recording rewrites every `expected`, but a case whose output is unchanged
# comes back byte for byte, so only the cases an intended change moved differ.
golden-update: bin/devregistry golden-full ## Re-record tests/golden/cases and cases-full after an intended output change
	GRUNTAS_VERSION=$(GOLDEN_VERSION) cargo build --profile $(GOLDEN_PROFILE) -p gruntas --features sessions
	GOLDEN_UPDATE=1 GRUNTAS_BIN=$(GOLDEN_DIR)/gruntas GRUNTAS_MCP_BIN=$(GOLDEN_DIR)/gruntas-mcp cargo test -p gruntas-golden
	GOLDEN_UPDATE=1 GOLDEN_CASES=cases-full GRUNTAS_BIN=$(GOLDEN_FULL) GRUNTAS_MCP_BIN=$(GOLDEN_DIR)/gruntas-mcp cargo test -p gruntas-golden
