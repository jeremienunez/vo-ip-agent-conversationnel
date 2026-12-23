# Changelog

All notable changes to the VoIP Server project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- SIP registrar with Digest authentication and calls between subscribers, built
  on `rvoip-sip` (ADR-001): ringing on several phones, busy, no answer, cancel,
  hold and resume
- Limit on the SIP password attempts, per account and per source address
- RTP relay between the phones, with G.711 µ-law/A-law transcoding and quality
  measurements (packet loss, jitter, estimated MOS)
- gRPC control interface of the signalling service, protected by a secret shared
  between the services (`INTERNAL_GRPC_TOKEN`)
- REST API: calls, statistics, journal, registrations, users and devices, with
  JWT authentication and an OpenAPI description
- PostgreSQL storage with migrations: users, devices, call journal
- NATS connection and call and registration events
- Consul registration
- OTLP trace export, Prometheus metrics on both services
- Orderly stop on SIGTERM and Ctrl+C: calls are hung up and journaled
- End-to-end tests between SIP user agents, SIPp scenarios, PostgreSQL and NATS
  tests, GitHub Actions workflow
- Dockerfile, configuration of Prometheus, Grafana, Loki and Tempo, environment
  template

### Changed
- The programs are now called `voip-signalling` and `voip-api` (previously
  `main` and `api_server`)
- Services listen on the loopback interface by default
- Rust 1.95 or later, required by `rvoip-sip`
- The Protocol Buffers compiler is no longer needed to build
- `docker-compose.yml`: Grafana moves to port 3001, and Consul, Redis, Kong and
  the observability stack are optional profiles

### Security
- `bincode`, no longer maintained, is replaced by JSON in the generic publish
  and request functions of the event bus. Events of the services are Protocol
  Buffers and do not change
- The NATS client is built without NKey authentication, which the services do
  not use: it brought `curve25519-dalek` 4 (RUSTSEC-2026-0620)
- `jsonwebtoken` 9 → 12: fixes GHSA-h395-gr6q-cpjc

### Fixed
- `docker-compose.yml` was not valid YAML and mounted files that did not exist
- `.gitignore` ignored every directory called `core`, including `crates/core`

### Removed
- `crates/core` from the workspace: it was listed but never committed, which
  prevented any build

### To Add
- See `TODO.md`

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

- **0.1.0** (2025-09-21): First functional version with basic services running
- **0.0.1** (2025-09-20): Initial project creation and planning