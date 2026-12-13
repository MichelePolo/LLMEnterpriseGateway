-- Phase 6.4b: budgets and rate limits on organization, project and key (ADR-0024).

-- The limits set on one level, as the Admin API `Limits` object: `budget` is the Budget
-- without its currency (always the organization currency), `rate_limits` the list of
-- RateLimit. One row per level that has ever been set; a level without a row has no
-- limits of its own. Rows of deleted projects and keys go with them.
CREATE TABLE limit_sets (
    level            TEXT NOT NULL CHECK (level IN ('organization', 'project', 'key')),
    target_id        TEXT NOT NULL,
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    project_id       TEXT REFERENCES projects(id) ON DELETE CASCADE,
    api_key_id       TEXT REFERENCES api_keys(id) ON DELETE CASCADE,
    budget           JSONB,
    rate_limits      JSONB NOT NULL DEFAULT '[]',
    revision         BIGINT NOT NULL DEFAULT 1,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (level, target_id)
);
CREATE INDEX limit_sets_org ON limit_sets (organization_id);

-- Spend of a budget sums the hourly aggregates and, for the last partial hour, the raw
-- events of one key, project or organization.
CREATE INDEX usage_hourly_project ON usage_hourly (project_id, bucket);
CREATE INDEX usage_hourly_key ON usage_hourly (api_key_id, bucket);
