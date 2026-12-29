# One command to run Synth Lab:  make
# Installs dependencies the first time, then starts the dev server at http://localhost:5173

.DEFAULT_GOAL := run
PORT ?= 5173

.PHONY: run install check test e2e clean desktop desktop-check bundle hooks

run: node_modules/.package-installed
	npm run dev -- --port $(PORT) --open

node_modules/.package-installed: package.json package-lock.json
	npm install
	@touch $@

install: node_modules/.package-installed

check: node_modules/.package-installed
	npm run check

test: node_modules/.package-installed
	npm test

e2e: node_modules/.package-installed
	npx playwright install chromium firefox webkit
	npm run e2e

# The Rust desktop port (docs/rust-desktop-port-plan.md). Needs rustup; the toolchain is pinned in desktop/.
desktop:
	cd desktop && cargo run -p synth-app

desktop-check:
	cd desktop && cargo xtask check

# Builds the universal .app and .dmg (macOS), then deletes what was compiled to make them.
# Keeps desktop/target/bundle. A failed build deletes nothing. The next cargo build starts from scratch.
bundle:
	cd desktop && cargo xtask bundle
	cd desktop && rm -rf target/debug target/release target/aarch64-apple-darwin target/x86_64-apple-darwin

# Git hooks in .githooks/: a formatting check on commit, the desktop check on push.
hooks:
	git config core.hooksPath .githooks

clean:
	rm -rf node_modules dist test-results playwright-report
