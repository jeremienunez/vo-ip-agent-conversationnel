# VoIP Microservices Platform

[![CI](https://github.com/jeremienunez/vo-ip-agent-conversationnel/actions/workflows/ci.yml/badge.svg)](https://github.com/jeremienunez/vo-ip-agent-conversationnel/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/rust-1.95%2B-orange.svg)](https://www.rust-lang.org/)

A SIP telephone exchange written in Rust: phones register, call each other
through a media relay, and a REST API drives and monitors the calls.

> **Status: development version.** It works on a trusted network. It is not
> ready to be exposed to the Internet: see [Limitations](#limitations).

## Features

- **SIP registrar** with Digest authentication, over UDP and TCP
- **Calls between subscribers** (back-to-back user agent): ringing on every
  phone of the callee, busy, no answer, cancel, hold and resume
- **RTP relay**, with transcoding between G.711 µ-law and A-law when the phones
  have no codec in common
- **Click-to-call**, call control and statistics through a REST API with JWT
- **Provisioning** of users and devices, and **call journal**, in PostgreSQL
- **Events** published on NATS (Protocol Buffers)
- **Observability**: Prometheus metrics (including packet loss and jitter),
  JSON logs, OpenTelemetry traces

## Architecture

```mermaid
graph LR
    PHONES[SIP phones] -- "SIP (UDP/TCP)" --> SIG
    PHONES <-- RTP --> SIG
    CLIENT[HTTP clients] -- "REST + JWT" --> API[voip-api]
    API -- gRPC --> SIG[voip-signalling<br/>registrar, B2BUA, RTP relay]
    API --> PG[(PostgreSQL)]
    SIG -- "accounts, call journal" --> PG
    SIG -- events --> NATS[NATS]
    SIG -. metrics .-> PROM[Prometheus]
    API -. metrics .-> PROM
```

| Crate | Role |
|-------|------|
| `crates/common` | Configuration, errors, storage, event bus, telemetry, gRPC contracts |
| `crates/media` | RTP relay between the two legs of a call, quality measurements |
| `crates/signalling` | SIP service (program `voip-signalling`) |
| `crates/api` | REST API (program `voip-api`) |
| `crates/testkit` | Signalling service and softphones for the integration tests |

PostgreSQL, NATS, Consul and the trace collector are optional: each one is used
only when its variable is set.

## Quick start

You need Rust (the version of `rust-toolchain.toml` is installed by `rustup`)
and two SIP softphones. On Debian or Ubuntu, install the libraries needed to
build with `apt install pkg-config libssl-dev cmake g++`. No Protocol Buffers
compiler is needed.

```bash
git clone https://github.com/jeremienunez/vo-ip-agent-conversationnel.git
cd vo-ip-agent-conversationnel

cp config/environments/dev.env.template .env
sed -i "s/^JWT_SECRET=.*/JWT_SECRET=$(openssl rand -hex 32)/" .env
sed -i "s/^INTERNAL_GRPC_TOKEN=.*/INTERNAL_GRPC_TOKEN=$(openssl rand -hex 32)/" .env
set -a; . ./.env; set +a

cargo build --workspace              # the first build takes several minutes
./target/debug/voip-signalling &     # SIP on 127.0.0.1:5060
./target/debug/voip-api &            # HTTP on 127.0.0.1:3000
```

Configure the softphones:

| Setting | Phone 1 | Phone 2 |
|---------|---------|---------|
| User | `alice` | `bob` |
| Password | `alice-dev-password` | `bob-dev-password` |
| Domain | `voip.local` | `voip.local` |
| Proxy / registrar address | `127.0.0.1:5060` | `127.0.0.1:5060` |

Dial `bob` from the first phone, or start the call from the API:

```bash
TOKEN=$(./target/debug/voip-api token alice agent)
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
     -d '{"from": "alice", "to": "bob"}' http://127.0.0.1:3000/api/v1/calls
```

If a phone runs on another machine, set `SIP_BIND_ADDR=0.0.0.0:5060` and
`SIP_ADVERTISED_IP` to the LAN address of the server.

### With Docker

```bash
docker compose up -d --build                    # PostgreSQL, NATS, both services
docker compose --profile observability up -d    # + Prometheus, Grafana, Loki, Tempo
```

Grafana is on <http://127.0.0.1:3001>, with a "VoIP overview" dashboard.

## REST API

The complete description is in [`docs/api/openapi.yaml`](docs/api/openapi.yaml).
Everything but the first three lines needs a bearer token. `voip-api token
<subject> [admin|agent] [seconds]` issues one; the subject of an agent is their
SIP username, and an agent only sees and controls their own calls.

| Method | Endpoint | Role | Description |
|--------|----------|------|-------------|
| `GET` | `/health` | – | State of the API and of what it depends on |
| `GET` | `/metrics` | – | Prometheus metrics |
| `GET` | `/info` | – | Service version |
| `GET` | `/api/v1/stats` | agent | Active calls, registered phones |
| `POST` | `/api/v1/calls` | agent | Connect two subscribers |
| `GET` | `/api/v1/calls` | agent | Live calls |
| `GET` | `/api/v1/calls/:id` | agent | A live or finished call |
| `DELETE` | `/api/v1/calls/:id` | agent | Hang up |
| `GET` | `/api/v1/history` | admin | Call journal |
| `GET` | `/api/v1/registrations` | admin | Registered phones |
| `GET` `POST` | `/api/v1/users` | admin | Users |
| `GET` `DELETE` | `/api/v1/users/:id` | admin | One user |
| `GET` `POST` | `/api/v1/users/:id/devices` | admin | SIP accounts of a user |
| `DELETE` | `/api/v1/devices/:id` | admin | Remove a SIP account |

The journal, the users and the devices need `DATABASE_URL`. The gRPC contract
between the two services is in `crates/common/proto/sip.proto`.

## Configuration

Both programs are configured by environment variables, all described in
[`docs/architecture/deployment.md`](docs/architecture/deployment.md#4-configuration--secrets).
The most useful ones:

| Variable | Default | Description |
|----------|---------|-------------|
| `SIP_BIND_ADDR` | `127.0.0.1:5060` | Address of the SIP service |
| `SIP_ADVERTISED_IP` | IP of `SIP_BIND_ADDR` | Address the phones can reach |
| `SIP_DOMAIN` | the advertised IP | Domain of the subscribers |
| `SIP_ACCOUNTS` | – | Test accounts, `user:password,…` |
| `SIP_AUTH_MAX_FAILURES` | `10` | Wrong passwords before a phone has to wait |
| `API_BIND_ADDR` | `127.0.0.1:3000` | Address of the REST API |
| `JWT_SECRET` | required by the API | Signs the access tokens |
| `INTERNAL_GRPC_TOKEN` | – | Secret between the API and the signalling service, required when they run on different machines |
| `DATABASE_URL` | – | PostgreSQL: accounts, users, call journal |
| `NATS_URL` | – | Event bus |
| `OTLP_ENDPOINT` | – | Trace collector (OTLP/gRPC) |

## Tests

```bash
make lint               # rustfmt and Clippy
make test               # unit tests, and calls between real SIP user agents
make test-integration   # the same, plus PostgreSQL and NATS
```

`make test-integration` needs `TEST_DATABASE_URL` and `TEST_NATS_URL`; the
servers of `docker compose` can be used. See [`tests/README.md`](tests/README.md).

## Limitations

- **No encryption**: SIP over TLS and SRTP are not available. Keep the service
  on a trusted network or behind a VPN.
- Password guessing is slowed down per account and per source address, not
  stopped: someone with many addresses can still try. Filter the access to
  port 5060 where you can.
- Calls only connect subscribers of the same server: no operator trunk, no call
  transfer, queue, recording or voicemail.
- G.711 only. No WebRTC.
- A single signalling instance: registrations and live calls are kept in its
  memory, and are lost when it restarts.
- Capacity is only roughly known. In one short SIPp run, on one machine and
  without RTP, an optimised build connected 1,000 calls out of 1,000 at 100
  calls per second, with a peak of 534 calls and 187 MB of memory.

The next steps are in [`TODO.md`](TODO.md), the design documents in
[`docs/`](docs/).
