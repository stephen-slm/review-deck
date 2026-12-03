CARGO ?= cargo
NATIVE_PKG := review-deck-native
NATIVE_APP := target/release/bundle/Review Deck.app
WAILS_APP := ./build/bin/review-deck.app

.PHONY: build run test lint bundle install wails-build wails-dev

## Build the native app in release mode.
build:
	$(CARGO) build -p $(NATIVE_PKG) --release

## Run the native app from source (unbundled; notifications fall back to osascript).
run:
	$(CARGO) run -p $(NATIVE_PKG)

## Run every workspace test.
test:
	$(CARGO) test --workspace

## Lint with clippy (warnings are errors) and check formatting.
lint:
	$(CARGO) clippy --workspace --all-targets -- -D warnings
	$(CARGO) fmt --all --check

## Assemble and ad-hoc sign target/release/bundle/Review Deck.app.
bundle:
	CARGO="$(CARGO)" ./scripts/bundle-macos.sh

## Copy the bundle to /Applications, replacing any previous copy.
install: bundle
	rm -rf "/Applications/Review Deck.app"
	ditto "$(NATIVE_APP)" "/Applications/Review Deck.app"

## Build the Wails app and re-sign so native notifications work.
wails-build:
	wails build
	@echo "Re-signing app bundle for macOS notifications..."
	codesign --force --deep --sign - $(WAILS_APP)

## Start the Wails dev server.
wails-dev:
	wails dev
