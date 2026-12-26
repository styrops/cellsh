.PHONY: build test root

VERSION = $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)

build:
	cargo build --release
	cargo build --release --manifest-path programs/Cargo.toml --target wasm32-wasip1 --target-dir target/programs
	programs/ripgrep/build.sh target/ripgrep
	# Removed first, since a cellsh that is running cannot be written over.
	rm -rf bin/programs bin/compiled bin/cellsh
	mkdir -p bin/programs
	cp target/release/cellsh bin/
	cp target/programs/wasm32-wasip1/release/*.wasm bin/programs/
	cp target/ripgrep/rg.wasm bin/programs/
	cp bin/programs/vim.wasm bin/programs/vi.wasm
	bin/cellsh --compile bin/compiled

test: build
	CELLSH=$(CURDIR)/bin/cellsh cargo test --workspace --release
	cargo test --manifest-path programs/Cargo.toml --release --target-dir target/programs
	cargo build --manifest-path sdk/cell/Cargo.toml --target wasm32-wasip1 --target-dir target/cell
	cargo test --manifest-path sdk/tui/Cargo.toml --target-dir target/tui
	$(MAKE) -C sdk/template test
	$(MAKE) -C sdk/heatpump test

# A signed bank with all programs. The key is made the first time.
KEY = $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/cellsh/key

root: build
	@root/build.sh bin/cellsh "$(KEY)" "$(VERSION)" "bin/root-$(VERSION).bank"
