-- Initial schema: people, their SIP devices, and the call journal.

CREATE TABLE users (
    id           UUID PRIMARY KEY,
    email        TEXT        NOT NULL,
    display_name TEXT,
    role         TEXT        NOT NULL DEFAULT 'agent' CHECK (role IN ('admin', 'agent')),
    status       TEXT        NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX users_email_key ON users (lower(email));

CREATE TABLE devices (
    id            UUID PRIMARY KEY,
    user_id       UUID        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- SIP address of record: sip:<auth_username>@<realm>
    auth_username TEXT        NOT NULL,
    realm         TEXT        NOT NULL,
    -- MD5(username:realm:password), see RFC 2617. It is enough to authenticate
    -- on this realm, so it must be protected like a password.
    auth_ha1      TEXT        NOT NULL,
    type          TEXT        NOT NULL DEFAULT 'softphone'
                  CHECK (type IN ('softphone', 'ip_phone', 'gateway')),
    status        TEXT        NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (realm, auth_username)
);

CREATE INDEX devices_user_id_idx ON devices (user_id);

CREATE TABLE call_sessions (
    id                  UUID PRIMARY KEY,
    -- SIP Call-ID of the caller's leg
    sip_call_id         TEXT        NOT NULL,
    -- Signalling instance that handled the call
    node                TEXT        NOT NULL,
    caller              TEXT        NOT NULL,
    callee              TEXT        NOT NULL,
    direction           TEXT        NOT NULL,
    codec               TEXT,
    started_at          TIMESTAMPTZ NOT NULL,
    answered_at         TIMESTAMPTZ,
    ended_at            TIMESTAMPTZ,
    outcome             TEXT        NOT NULL,
    sip_status          INTEGER,
    end_reason          TEXT,
    packet_loss_percent DOUBLE PRECISION,
    jitter_ms           DOUBLE PRECISION,
    mos                 DOUBLE PRECISION
);

CREATE INDEX call_sessions_started_at_idx ON call_sessions (started_at DESC);
CREATE INDEX call_sessions_open_idx ON call_sessions (node) WHERE ended_at IS NULL;
