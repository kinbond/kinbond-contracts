.PHONY: all check fmt lint test build

all: check build

check: fmt lint test

fmt:
	cargo fmt --check

lint:
	cargo clippy --all-targets -- -D warnings

test:
	cargo test

build:
	stellar contract build
	@ls -l target/wasm32v1-none/release/*.wasm
