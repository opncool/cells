.PHONY: setup ensure-bin build-examples test verify dev pack

CELLS_DEV := ./bin/cells-dev
HELLO_MANIFEST := examples/hello/Cargo.toml
FANOUT_MANIFEST := examples/fanout/Cargo.toml
CITY_GUIDE_MANIFEST := examples/city-guide/Cargo.toml
PROJECT ?= examples/hello
PACKAGE ?= .local/cell.tar.gz

setup: ensure-bin
	rustup component add rustfmt clippy
	rustup target add wasm32-wasip2

ensure-bin:
	$(CELLS_DEV) --ensure

build-examples:
	cargo build --manifest-path $(HELLO_MANIFEST) --target wasm32-wasip2 --release
	cargo build --manifest-path $(FANOUT_MANIFEST) --target wasm32-wasip2 --release
	cargo build --manifest-path $(CITY_GUIDE_MANIFEST) --target wasm32-wasip2 --release

test:
	cargo test --manifest-path crates/cells-sdk/Cargo.toml
	cargo test --manifest-path $(HELLO_MANIFEST)
	cargo test --manifest-path $(FANOUT_MANIFEST)
	cargo test --manifest-path $(CITY_GUIDE_MANIFEST)

verify: build-examples test
	python3 scripts/sync-developer-docs.py --check
	cargo fmt --manifest-path crates/cells-sdk/Cargo.toml -- --check
	cargo fmt --manifest-path $(HELLO_MANIFEST) -- --check
	cargo fmt --manifest-path $(FANOUT_MANIFEST) -- --check
	cargo fmt --manifest-path $(CITY_GUIDE_MANIFEST) -- --check
	cargo clippy --manifest-path $(HELLO_MANIFEST) --target wasm32-wasip2 --all-targets -- -D warnings
	cargo clippy --manifest-path $(FANOUT_MANIFEST) --target wasm32-wasip2 --all-targets -- -D warnings
	cargo clippy --manifest-path $(CITY_GUIDE_MANIFEST) --target wasm32-wasip2 --all-targets -- -D warnings

dev: ensure-bin
	$(CELLS_DEV) dev --manifest-dir "$(PROJECT)"

pack: ensure-bin
	$(CELLS_DEV) pack --manifest-dir "$(PROJECT)" --output "$(PACKAGE)"
