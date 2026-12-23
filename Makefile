CARGO ?= cargo
# Lowest acceptable share of lines run by the tests, in percent.
MIN_COVERAGE ?= 90

.DEFAULT_GOAL := help
.PHONY: help bootstrap build fmt lint test behaviour test-integration coverage audit load fuzz voice up down

help: ## Show this list
	@awk -F ':.*## ' '/^[a-z-]+:.*## / { printf "  %-18s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

bootstrap: ## Install the toolchain and the tools
	./scripts/bootstrap.sh

build: ## Build both programs, optimised
	$(CARGO) build --release --locked --bin voip-signalling --bin voip-api

fmt: ## Format the code
	$(CARGO) fmt

lint: ## Check the format, Clippy and the documentation
	$(CARGO) fmt --check
	$(CARGO) clippy --workspace --all-targets --all-features --locked -- -D warnings
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc --workspace --no-deps --locked

test: ## Run the tests that need nothing installed
	$(CARGO) test --workspace --locked

behaviour: ## Play the scenarios of features/, and show each sentence
	$(CARGO) test -p voip-signalling --locked --test behaviour

# These two need PostgreSQL, NATS and SIPp: see docs/development/tests.md.
test-integration: ## Run every test
	$(CARGO) test --workspace --locked -- --include-ignored

coverage: ## Run every test, and measure what they cover
	$(CARGO) llvm-cov --workspace --locked --ignore-filename-regex testkit \
		--fail-under-lines $(MIN_COVERAGE) -- --include-ignored

audit: ## Check the dependencies: vulnerabilities, licenses, origin
	$(CARGO) deny --all-features check

load: ## Measure what a server can carry: ONLY=conversations SECONDS=10
	$(CARGO) bench -p voip-signalling --locked --bench load -- $(or $(ONLY),everything) $(SECONDS)

# Built without optimisation, to notice the overflows too.
fuzz: ## Attack the services with damaged messages: SECONDS=60 SEED=1
	FUZZ_SECONDS=$(or $(SECONDS),60) FUZZ_SEED=$(or $(SEED),$(shell date +%s)) $(CARGO) test --locked \
		-p voip-signalling -p voip-api --test hostile_messages --test hostile_network \
		--test concurrency --test rest -- damaged hostile restless --nocapture

voice: ## Make a call with recorded voices, and keep what each party heard
	$(CARGO) run -p voip-testkit --example voice -- $(or $(FOLDER),target/voice)

up: ## Start the platform with Docker
	docker compose up --detach --build --wait

down: ## Stop it
	docker compose down
