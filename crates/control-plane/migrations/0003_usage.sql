-- Phase 6.4a: price lists and usage ledger (ADR-0012, ADR-0013).

-- A price list never changes once saved: a new price is a new list with a later
-- `effective_from`. `entries` holds the PriceEntry items of the Admin API.
CREATE TABLE price_lists (
    id               TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    effective_from   TIMESTAMPTZ NOT NULL,
    currency         TEXT NOT NULL,
    entries          JSONB NOT NULL,
    revision         BIGINT NOT NULL DEFAULT 1,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX price_lists_org ON price_lists (organization_id, effective_from DESC);

-- Usage events, one row per inference request, partitioned by month of `occurred_at`
-- (UTC). Partitions are created by the ingester before the first insert of a month and
-- dropped by the retention task. No foreign keys: the ledger outlives deleted keys and
-- projects, and it is written by events, not by the Admin API.
CREATE TABLE usage_events (
    event_id              TEXT NOT NULL,
    request_id            TEXT NOT NULL,
    occurred_at           TIMESTAMPTZ NOT NULL,
    received_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    source                TEXT NOT NULL,
    config_version        BIGINT NOT NULL,
    organization_id       TEXT NOT NULL,
    project_id            TEXT NOT NULL,
    api_key_id            TEXT NOT NULL,
    user_id               TEXT,
    model                 TEXT NOT NULL,
    deployment_id         TEXT,
    provider_family       TEXT,
    upstream_model        TEXT,
    dialect               TEXT NOT NULL,
    stream                BOOLEAN NOT NULL,
    status                TEXT NOT NULL,
    stop_reason           TEXT,
    error_category        TEXT,
    http_status           INTEGER,
    attempts              INTEGER NOT NULL,
    input_tokens          BIGINT NOT NULL DEFAULT 0,
    cached_input_tokens   BIGINT NOT NULL DEFAULT 0,
    cache_write_tokens    BIGINT NOT NULL DEFAULT 0,
    output_tokens         BIGINT NOT NULL DEFAULT 0,
    reasoning_tokens      BIGINT NOT NULL DEFAULT 0,
    usage_source          TEXT,
    cost                  NUMERIC(24, 10) NOT NULL DEFAULT 0,
    currency              TEXT NOT NULL,
    price_list_id         TEXT,
    duration_ms           BIGINT NOT NULL,
    time_to_first_token_ms BIGINT
) PARTITION BY RANGE (occurred_at);
CREATE INDEX usage_events_org_time ON usage_events (organization_id, occurred_at);
CREATE INDEX usage_events_request ON usage_events (request_id);

-- Ids of the events already stored, for at-least-once delivery. A unique index on the
-- partitioned table would have to include the partition key; this table does not.
CREATE TABLE usage_event_ids (
    event_id     TEXT PRIMARY KEY,
    received_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX usage_event_ids_received ON usage_event_ids (received_at);

-- Aggregates that `GET /usage` and the console read; the ingester updates them in the
-- same transaction as the events. Empty strings stand for "none" so that they can be
-- part of the primary key.
CREATE TABLE usage_hourly (
    bucket               TIMESTAMPTZ NOT NULL,
    organization_id      TEXT NOT NULL,
    project_id           TEXT NOT NULL,
    api_key_id           TEXT NOT NULL,
    model                TEXT NOT NULL,
    deployment_id        TEXT NOT NULL,
    provider_family      TEXT NOT NULL,
    user_id              TEXT NOT NULL,
    currency             TEXT NOT NULL,
    requests             BIGINT NOT NULL DEFAULT 0,
    errors               BIGINT NOT NULL DEFAULT 0,
    estimated            BIGINT NOT NULL DEFAULT 0,
    input_tokens         BIGINT NOT NULL DEFAULT 0,
    cached_input_tokens  BIGINT NOT NULL DEFAULT 0,
    cache_write_tokens   BIGINT NOT NULL DEFAULT 0,
    output_tokens        BIGINT NOT NULL DEFAULT 0,
    reasoning_tokens     BIGINT NOT NULL DEFAULT 0,
    cost                 NUMERIC(24, 10) NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket, organization_id, project_id, api_key_id, model, deployment_id,
                 provider_family, user_id, currency)
);
CREATE INDEX usage_hourly_org ON usage_hourly (organization_id, bucket);

-- Same shape by day (UTC); copies the primary key and the index too.
CREATE TABLE usage_daily (LIKE usage_hourly INCLUDING ALL);
