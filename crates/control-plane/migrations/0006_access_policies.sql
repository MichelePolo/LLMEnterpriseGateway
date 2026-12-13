-- Access policies in Cedar (fase 6.4d, ADR-0015, ADR-0026). Only `forbid` rules: the
-- base `permit` is implicit. The source is validated against the gateway Cedar schema
-- before every write; the snapshot carries the enabled ones.
CREATE TABLE access_policies (
    id               TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    description      TEXT,
    language         TEXT NOT NULL DEFAULT 'cedar' CHECK (language = 'cedar'),
    source           TEXT NOT NULL,
    enabled          BOOLEAN NOT NULL DEFAULT true,
    revision         BIGINT NOT NULL DEFAULT 1,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, name)
);

CREATE INDEX access_policies_enabled ON access_policies (organization_id) WHERE enabled;
