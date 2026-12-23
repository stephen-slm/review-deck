CARGO ?= cargo
NATIVE_PKG := review-deck-native
NATIVE_APP := target/release/bundle/Review Deck.app
VISUAL_SMOKE_DIR ?= target/visual-smoke

.PHONY: build run test lint bundle install visual-smoke

## Build the native app in release mode.
build:
	$(CARGO) build -p $(NATIVE_PKG) --release

## Run the native app from source (unbundled; notifications fall back to osascript).
run:
	$(CARGO) run -p $(NATIVE_PKG)

## Capture isolated native fixture PNGs in $(VISUAL_SMOKE_DIR) (macOS).
visual-smoke:
	$(CARGO) run -p $(NATIVE_PKG) --features visual-smoke --bin review-deck-visual-smoke -- "$(VISUAL_SMOKE_DIR)"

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
