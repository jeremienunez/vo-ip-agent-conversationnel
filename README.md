# VoIP platform

[![CI](https://github.com/jeremienunez/vo-ip-agent-conversationnel/actions/workflows/ci.yml/badge.svg)](https://github.com/jeremienunez/vo-ip-agent-conversationnel/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/rust-1.95-orange.svg)](https://www.rust-lang.org/)

A SIP telephone exchange written in Rust: phones register, call each other
through a media relay, and a REST API drives and monitors the calls.

The SIP and media stacks are ours: no telephony library is used. Only the
cryptographic primitives (AES, SHA, HMAC, TLS) come from established crates.

> **Status: development version.** It has been tested with its own softphones
> and with SIPp, not yet with commercial phones nor on the Internet: see
> [Limitations](#limitations).

## Features

- **SIP registrar** with Digest authentication, over UDP, TCP and TLS
- **Calls between subscribers** (back-to-back user agent): ringing on every
  phone of the callee, busy, no answer, cancel, hold and resume
- **Transfers**, announced or not, from a phone or from the API
- **Audio relay** (RTP and RTCP) with G.711 µ-law/A-law conversion; the codecs
  the server does not know go through untouched when both phones have them
- **Encrypted audio** (SRTP), even when the other phone does not encrypt
- **Keys** (DTMF) passed on, in the audio (RFC 4733) or in SIP INFO
- **Protection** against password guessing, replayed registrations and audio
  injected by strangers
- **REST API** with JWT: click-to-call, call control, users, SIP accounts, call
  journal in PostgreSQL
- **Events** on NATS, Prometheus metrics (packet loss, jitter, MOS), JSON logs,
  OpenTelemetry traces

## Architecture

```mermaid
graph LR
    PHONES[SIP phones] -- "SIP (UDP, TCP, TLS)" --> SIG
    PHONES <-- "RTP, SRTP" --> SIG
    CLIENT[HTTP clients] -- "REST + JWT" --> API[voip-api]
    API -- gRPC --> SIG[voip-signalling]
    API --> PG[(PostgreSQL)]
    SIG -- "accounts, call journal" --> PG
    SIG -- events --> NATS[NATS]
    SIG -. metrics .-> PROM[Prometheus]
    API -. metrics .-> PROM
```

PostgreSQL, NATS, Consul and the trace collector are optional: each one is used
only when its variable is set.

### Where things are

| Folder | Contents |
|--------|----------|
| `crates/sip` | SIP stack: messages, transports, transactions, dialogs, endpoint |
| `crates/media` | Media stack: SDP, negotiation, G.711, RTP, SRTP, relay |
| `crates/core` | Rules of the telephone service. No network, no database |
| `crates/signalling` | The SIP server (program `voip-signalling`) |
| `crates/api` | The REST API (program `voip-api`) |
| `crates/common` | Settings, storage, events, telemetry, gRPC contracts |
| `crates/testkit` | Softphones, recorded voices and damaged messages for the tests |
| `features/` | What the service does, as scenarios in plain English that the tests play |
| `config/` | Settings of the development environment |
| `docs/` | [Architecture, decisions, development, project](docs/README.md) |
| `scripts/` | Bootstrap, development certificate, smoke test, release notes |

Every `lib.rs`, and every `mod.rs` of a folder with several files, starts with
the list of what is there.
The dependencies only go one way: `signalling` plugs `sip` and `media` into the
rules of `core`, which know neither of them.

## Quick start

You need a C compiler, Rust (`rustup` installs the version of
`rust-toolchain.toml`) and two SIP softphones.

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
make up                                         # PostgreSQL, NATS, both services
./scripts/smoke-test.sh                         # check that they answer
docker compose --profile observability up -d    # + Prometheus, Grafana, Loki, Tempo
```

Grafana is on <http://127.0.0.1:3001>, with a "VoIP overview" dashboard.

### With encryption

```bash
./scripts/dev-certificate.sh voip.local 127.0.0.1
export SIP_TLS_BIND_ADDR=127.0.0.1:5061 \
       SIP_TLS_CERT_PATH=config/tls/certificate.pem \
       SIP_TLS_KEY_PATH=config/tls/key.pem
```

Tell the softphones to trust `config/tls/certificate.pem` and to connect to port
5061 over TLS. Their audio is then encrypted too, unless `MEDIA_ENCRYPTION` says
otherwise.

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
| `POST` | `/api/v1/calls/:id/transfer` | agent | Give one's place to someone else |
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
[`docs/architecture/deployment.md`](docs/architecture/deployment.md#4-variables).
The most useful ones:

| Variable | Default | Description |
|----------|---------|-------------|
| `SIP_BIND_ADDR` | `127.0.0.1:5060` | Address of the SIP service (UDP and TCP) |
| `SIP_TLS_BIND_ADDR` | – | Address for TLS, with `SIP_TLS_CERT_PATH` and `SIP_TLS_KEY_PATH` |
| `SIP_ADVERTISED_IP` | IP of `SIP_BIND_ADDR` | Address the phones can reach |
| `SIP_DOMAIN` | the advertised IP | Domain of the subscribers |
| `SIP_ACCOUNTS` | – | Test accounts, `user:password,…` |
| `MEDIA_ENCRYPTION` | `auto` | Encrypted audio: `auto`, `on_request` or `required` |
| `API_BIND_ADDR` | `127.0.0.1:3000` | Address of the REST API |
| `JWT_SECRET` | required by the API | Signs the access tokens |
| `INTERNAL_GRPC_TOKEN` | – | Secret between the API and the signalling service, required when they run on different machines |
| `DATABASE_URL` | – | PostgreSQL: accounts, users, call journal |
| `NATS_URL` | – | Event bus |
| `OTLP_ENDPOINT` | – | Trace collector (OTLP/gRPC) |

## Development

```bash
make help               # every command
make lint               # format, Clippy, documentation
make test               # what needs nothing installed, real calls included
make voice              # a call with recorded voices, to listen to
make behaviour          # the scenarios of features/, sentence by sentence
make coverage           # every test, with PostgreSQL, NATS and SIPp
make audit              # vulnerabilities and licenses of the dependencies
make fuzz SECONDS=60    # attack the services with damaged messages
make load               # how much can this machine carry?
```

[`docs/development/`](docs/development/README.md) says where to change what, the
rules of the code, how the [tests](docs/development/tests.md) work and how to
[publish a version](docs/development/releases.md).

## Capacity

Measured on 2026-12-23 with `make load`, on a virtual machine with 8 virtual
cores that was also running other programs. The phones were on the same machine:
a real network will do worse.

| Measure | Result |
|---------|--------|
| 1,000 conversations with audio | no audio lost, 1.7 cores and 88 MB of memory for the server |
| Calls started and ended without a pause | up to 1,100 per second |
| 58,000 calls in ten minutes | none failed, memory stable at 102 MB, no file left open |
| 2,000 phones that all come back at once | all registered in less than 4 seconds |
| 40,000 requests per second from one unknown address | the calls of the subscribers go on: none refused, no audio lost |
| 1,000 simultaneous SIPp calls, 100 new ones per second, without audio | none failed, 82 MB of memory for the server |
| Memory of the server at rest | 8 MB |

## Limitations

- Tested with its own softphones and with SIPp only. Try your phones before
  relying on it.
- The server never opens a TLS connection to a phone: a phone on TLS is called
  through the connection it registered with, and has to keep it open.
- Password guessing and floods are limited per source address: someone with
  thousands of addresses can still try. Filter the access to the SIP ports where
  you can.
- Nothing limits the number of calls of one subscriber, nor the requests of one
  client of the API.
- Calls only connect subscribers of the same server: no operator trunk, queue or
  recording.
- No messaging: neither voicemail nor text messages.
- G.711 is the only codec the server converts. No WebRTC.
- A single signalling instance: registrations and live calls are kept in its
  memory, and are lost when it restarts.
- The traffic between the two services is not encrypted: keep it on a private
  network.

The next steps are in [`TODO.md`](TODO.md).
