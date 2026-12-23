# Changelog

All notable changes to the VoIP Server project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Load measurements of the server on its own (`make load`): conversations, calls
  per second, return of every phone at once, flood, endurance
- Concurrency tests: both parties hang up, answer, cancel or change the audio at
  the same time; the server stops in the rush; requests to the API that cross
- Security tests: known attacks one by one, damaged messages read by the code
  and sent to both services (`make fuzz` for longer campaigns)
- Weekly run of longer campaigns (`weekly.yml`)
- `API_REQUEST_TIMEOUT_SECS`: time given to a client of the API

### Security
- An address where no phone has proved who it is may send 200 messages per
  second: a single one could keep every subscriber waiting
- Passwords tried in parallel are counted like the others
- Wrong passwords given by a stranger no longer lock the subscriber out
- The refusal sent to a stranger is not repeated any more: it could be aimed at
  a third party
- One address can no longer take every TCP connection, and unfinished requests
  no longer hold the API
- Messages with thousands of routes or codecs no longer slow the server down,
  and a session description cannot carry attributes from one phone to the other
- Invented HTTP methods no longer fill the memory with metrics

### Fixed
- A hang-up that crossed the answer, or came during a change of the audio, could
  be lost: the call stayed open until the silence was noticed, a minute later
- The end of a call no longer waits for a phone that has disappeared
- The stop of the server no longer waits for a call that arrives at that moment
- A null character sent to the API gives a refusal, not an internal error

## [0.2.0] - 2026-12-23

First version that carries calls.

### Added
- SIP stack written for the platform (`crates/sip`, ADR-002): messages, UDP, TCP
  and TLS transports, transactions, dialogs, Digest authentication
- Media stack written for the platform (`crates/media`): SDP, negotiation, G.711
  with µ-law/A-law conversion, RTP and RTCP relay, SRTP
- SIP registrar and calls between subscribers: ringing on several phones, busy,
  no answer, cancel, hold and resume, keys (DTMF)
- Transfers, announced or not, from a phone (REFER) or from the API
  (`POST /api/v1/calls/:id/transfer`)
- SIP over TLS (`SIP_TLS_BIND_ADDR`, `SIP_TLS_CERT_PATH`, `SIP_TLS_KEY_PATH`)
  and encrypted audio (`MEDIA_ENCRYPTION`)
- Limit on the SIP password attempts, per account and per source address
- Quality measurements: packet loss, jitter, estimated MOS
- gRPC control interface of the signalling service, protected by a secret shared
  between the services (`INTERNAL_GRPC_TOKEN`)
- REST API: calls, statistics, journal, registrations, users and devices, with
  JWT authentication and an OpenAPI description
- PostgreSQL storage with migrations: users, devices, call journal
- NATS connection, call and registration events
- Consul registration
- OTLP trace export, Prometheus metrics on both services
- Orderly stop on SIGTERM and Ctrl+C: calls are hung up and journaled
- Tests: softphones that check what they hear, SIPp over UDP, TCP and TLS, a
  thousand simultaneous calls, both programs run as in production; load
  measurement (`make load`)
- Behaviour described in plain English (`features/`, Gherkin) and played on the
  real service with Cucumber (`make behaviour`)
- Recorded voices in the tests, compared with what each party hears: same or
  different audio formats, encryption, hold, transfer, and an echo by SIPp.
  `make voice` makes such a call and keeps the sound of both sides
- CI: coverage threshold, audit of the dependencies (`deny.toml`), image started
  and queried; weekly security check; publication of the image and of the notes
  on each version tag
- Dockerfile, configuration of Prometheus, Grafana, Loki and Tempo, environment
  template, development certificate and smoke test scripts

### Changed
- The rules of the telephone service are isolated in `crates/core`, without
  network nor database
- The programs are now called `voip-signalling` and `voip-api` (previously
  `main` and `api_server`)
- Services listen on the loopback interface by default
- Rust 1.95. A C compiler is all that is needed to build: neither `protoc`,
  OpenSSL, `cmake` nor a C++ compiler
- `docker-compose.yml`: Grafana moves to port 3001, Consul and the observability
  stack are optional profiles
- The planning documents of 2025 are in `docs/project`
- A metric that cannot be registered stops the service at startup with an error
- Dependabot proposes together the crates that only build together

### Security
- `bincode` and `chrono`, no longer maintained, are gone
- The NATS client is built without NKey authentication, which the services do
  not use: it brought `curve25519-dalek` 4 (RUSTSEC-2026-0620)

### Fixed
- `docker-compose.yml` was not valid YAML and mounted files that did not exist
- `.gitignore` ignored every directory called `core`, including `crates/core`

### Removed
- Redis and Kong from `docker-compose.yml`, and the gRPC contracts of services
  that do not exist (authentication, media, monitoring, provisioning, routing)

## [0.1.0] - 2025-09-21

### Added
- Initial project structure with 5 active crates
- Basic HTTP API server with health/info endpoints
- Signalling service with heartbeat monitoring
- Protocol buffer definitions for all services
- Common error handling framework
- Basic telemetry with JSON logging
- Event bus abstraction (not connected)
- Media relay structure (stub)
- Build and deployment scripts

### Changed
- Migrated from Rust 1.82 to 1.90 (September 2025)
- Updated all dependencies to latest versions:
  - tokio 1.41 → 1.47
  - axum 0.7
  - tonic 0.12
  - async-nats 0.38
  - opentelemetry 0.27
- Simplified workspace from 20 planned crates to 5 active
- Unified Result type to use `voip_common::Result`
- Consolidated telemetry implementation in common crate

### Fixed
- 212 compilation errors from outdated API usage
- tonic-build: `compile()` → `compile_protos()`
- async-nats error handling with proper Boxing
- Proto module structure with correct imports
- ConfigError conversion to VoipError
- Lifetime issues in EventBus publish/subscribe

### Removed
- Legacy `/src` directory structure
- Duplicate telemetry implementation in core
- Serde derives from proto types (prost_types incompatibility)
- 15 non-existent crates from workspace
- anyhow dependency from service crates

### Security
- All dependencies updated to latest secure versions
- No known vulnerabilities in current stack

## [0.0.1] - 2025-09-20

### Added
- Initial project scaffolding
- Basic Cargo workspace setup
- Proto definitions for common types
- README with project vision
- Architecture documentation structure

---

## Version History Summary

- **0.2.0** (2026-12-23): First version that carries calls
- **0.1.0** (2025-09-21): First functional version with basic services running
- **0.0.1** (2025-09-20): Initial project creation and planning
