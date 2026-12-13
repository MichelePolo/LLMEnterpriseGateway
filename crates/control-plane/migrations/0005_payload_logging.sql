-- Phase 6.4c: payload logging policy and payload store (ADR-0005, ADR-0025).

-- The logging policy set on one level, as the Admin API `LoggingPolicy` object (absent
-- fields inherit). One row per level that has ever been set; rows of deleted projects
-- and keys go with them.
CREATE TABLE logging_policies (
    level            TEXT NOT NULL CHECK (level IN ('organization', 'project', 'key')),
    target_id        TEXT NOT NULL,
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    project_id       TEXT REFERENCES projects(id) ON DELETE CASCADE,
    api_key_id       TEXT REFERENCES api_keys(id) ON DELETE CASCADE,
    policy           JSONB NOT NULL DEFAULT '{}',
    revision         BIGINT NOT NULL DEFAULT 1,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (level, target_id)
);
CREATE INDEX logging_policies_org ON logging_policies (organization_id);

-- One data key per organization (AES-256-GCM), sealed with the master key. Payloads are
-- encrypted with it; deleting the row makes them unreadable (crypto-shredding).
CREATE TABLE organization_data_keys (
    organization_id  TEXT PRIMARY KEY REFERENCES organizations(id) ON DELETE CASCADE,
    sealed_key       BYTEA NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Recorded payloads: metadata in clear for listing and expiry, content encrypted with the
-- organization data key (request and response as one JSON document).
CREATE TABLE payloads (
    request_id       TEXT PRIMARY KEY,
    event_id         TEXT NOT NULL UNIQUE,
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    project_id       TEXT NOT NULL,
    api_key_id       TEXT NOT NULL,
    captured_at      TIMESTAMPTZ NOT NULL,
    expires_at       TIMESTAMPTZ NOT NULL,
    model            TEXT NOT NULL,
    dialect          TEXT NOT NULL,
    stream           BOOLEAN NOT NULL,
    status           TEXT NOT NULL,
    http_status      INTEGER,
    redacted         BOOLEAN NOT NULL,
    size_bytes       BIGINT NOT NULL,
    sealed           BYTEA NOT NULL
);
CREATE INDEX payloads_org_time ON payloads (organization_id, captured_at DESC, request_id DESC);
CREATE INDEX payloads_expiry ON payloads (expires_at);
