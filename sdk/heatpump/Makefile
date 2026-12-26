.PHONY: build package test

# The repository of cellsh, where `make build` was done.
CELLSH_REPO ?= $(CURDIR)/../..
CELLSH ?= $(CELLSH_REPO)/bin/cellsh
VERSION ?= $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
PROGRAM = target/wasm32-wasip1/release/heatpump.wasm

build:
	cargo build --release --target wasm32-wasip1

# A signed package that `cellsh install` takes.
package: build
	CELLSH=$(CELLSH) $(CELLSH_REPO)/sdk/package.sh package heatpump $(PROGRAM) $(VERSION) bin/heatpump-$(VERSION).bank

test: build
	CELLSH=$(CELLSH) PACKAGE=$(CELLSH_REPO)/sdk/package.sh cargo test
