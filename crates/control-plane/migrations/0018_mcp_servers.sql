-- MCP servers (ADR-0064, phase 9.3). `project_ids` may keep a project deleted later: no
-- key of it reaches a node.
CREATE TABLE mcp_servers (
    id                        TEXT PRIMARY KEY,
    organization_id           TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    name                      TEXT NOT NULL,
    url                       TEXT NOT NULL,
    credential_header         TEXT,
    credential_enc            BYTEA,
    credential_last_four      TEXT,
    credential_updated_at     TIMESTAMPTZ,
    on_premises               BOOLEAN NOT NULL,
    all_projects              BOOLEAN NOT NULL DEFAULT false,
    project_ids               TEXT[] NOT NULL DEFAULT '{}',
    elicitation               BOOLEAN NOT NULL DEFAULT false,
    timeout_ms                BIGINT NOT NULL,
    enabled                   BOOLEAN NOT NULL DEFAULT true,
    -- The last reading of the catalog, successful or not, as the Admin API returns it.
    last_read                 JSONB,
    -- Version the last successful reading spoke: where the nodes start from.
    protocol                  TEXT,
    instructions_declared     TEXT,
    instructions_approved     TEXT,
    revision                  BIGINT NOT NULL DEFAULT 1,
    created_at                TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at                TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, name)
);

-- What a server declares and what an administrator approved of it. The definitions are
-- JSON kept as TEXT: JSONB would lose the order of the members, which the model reads.
-- The key can be longer than an index entry, so its digest is in the primary key.
CREATE TABLE mcp_elements (
    server_id        TEXT NOT NULL REFERENCES mcp_servers(id) ON DELETE CASCADE,
    kind             TEXT NOT NULL CHECK (kind IN ('tool', 'resource', 'resource_template', 'prompt')),
    key              TEXT NOT NULL,
    key_digest       TEXT NOT NULL,
    -- NULL: the last reading did not find it.
    declared         TEXT,
    declared_digest  TEXT,
    -- The server declares the same key more than once.
    duplicate        BOOLEAN NOT NULL DEFAULT false,
    -- NULL: not approved.
    approved         TEXT,
    approved_digest  TEXT,
    approved_at      TIMESTAMPTZ,
    approved_by      JSONB,
    PRIMARY KEY (server_id, kind, key_digest),
    CHECK (declared IS NOT NULL OR approved IS NOT NULL)
);

-- Calls to MCP servers, one row per event `lgw.mcp.called`: partitions, retention and
-- event ids as for usage_events (0003). No cost, and never arguments or results.
CREATE TABLE mcp_calls (
    event_id         TEXT NOT NULL,
    request_id       TEXT NOT NULL,
    occurred_at      TIMESTAMPTZ NOT NULL,
    received_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    source           TEXT NOT NULL,
    config_version   BIGINT NOT NULL,
    organization_id  TEXT NOT NULL,
    project_id       TEXT NOT NULL,
    api_key_id       TEXT NOT NULL,
    server_id        TEXT NOT NULL,
    server           TEXT NOT NULL,
    local            BOOLEAN NOT NULL,
    operation        TEXT NOT NULL,
    -- NULL: the request named something outside the catalog.
    item             TEXT,
    client_protocol  TEXT,
    -- NULL: the server was not called.
    server_protocol  TEXT,
    status           TEXT NOT NULL,
    code             TEXT,
    request_bytes    BIGINT,
    response_bytes   BIGINT,
    duration_ms      BIGINT NOT NULL,
    guardrails       JSONB
) PARTITION BY RANGE (occurred_at);
CREATE INDEX mcp_calls_org_time ON mcp_calls (organization_id, occurred_at);
CREATE INDEX mcp_calls_request ON mcp_calls (request_id);

-- Aggregates of `GET /usage/mcp`. An item can be longer than an index entry: the unique
-- index has its md5, and the ingester names the same expression.
CREATE TABLE mcp_hourly (
    bucket           TIMESTAMPTZ NOT NULL,
    organization_id  TEXT NOT NULL,
    project_id       TEXT NOT NULL,
    api_key_id       TEXT NOT NULL,
    server_id        TEXT NOT NULL,
    item             TEXT NOT NULL,
    calls            BIGINT NOT NULL DEFAULT 0,
    errors           BIGINT NOT NULL DEFAULT 0,
    denied           BIGINT NOT NULL DEFAULT 0,
    -- Calls that reached the server, and their total duration.
    reached          BIGINT NOT NULL DEFAULT 0,
    duration_ms      BIGINT NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX mcp_hourly_key ON mcp_hourly
    (bucket, organization_id, project_id, api_key_id, server_id, md5(item));
CREATE INDEX mcp_hourly_org ON mcp_hourly (organization_id, bucket);
CREATE INDEX mcp_hourly_project ON mcp_hourly (project_id, bucket);
CREATE TABLE mcp_daily (LIKE mcp_hourly INCLUDING ALL);

-- Facts of an audit event that its other columns cannot say, such as the elements approved.
ALTER TABLE audit_events ADD COLUMN details JSONB;
