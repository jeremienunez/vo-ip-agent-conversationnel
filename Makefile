CARGO ?= cargo

.PHONY: fmt lint test test-integration miri build bootstrap check-memory

fmt:
	$(CARGO) fmt

lint:
	$(CARGO) fmt --check
	$(CARGO) clippy --workspace --all-targets --all-features -- -D warnings

test:
	$(CARGO) test --workspace

# Needs TEST_DATABASE_URL and TEST_NATS_URL, see tests/README.md
test-integration:
	$(CARGO) test --workspace -- --include-ignored

miri:
	$(CARGO) miri test --workspace

build:
	$(CARGO) build --workspace

check-memory:
	heaptrack --version >/dev/null 2>&1 || { echo "heaptrack not installed"; exit 1; }
	$(CARGO) build --release --workspace

bootstrap:
	rustup toolchain install $(shell awk -F '"' '/channel/ { print $$2 }' rust-toolchain.toml)
	rustup component add rustfmt clippy miri
