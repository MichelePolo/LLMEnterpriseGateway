-- Guardrails (ADR-0063, phase 9.2): the content rules of one level, as the Admin API
-- `GuardrailRule` list. One row per level that has ever had any; rows of deleted projects
-- and keys go with them.
CREATE TABLE guardrail_sets (
    level            TEXT NOT NULL CHECK (level IN ('organization', 'project', 'key')),
    target_id        TEXT NOT NULL,
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    project_id       TEXT REFERENCES projects(id) ON DELETE CASCADE,
    api_key_id       TEXT REFERENCES api_keys(id) ON DELETE CASCADE,
    rules            JSONB NOT NULL DEFAULT '[]',
    revision         BIGINT NOT NULL DEFAULT 1,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (level, target_id)
);
CREATE INDEX guardrail_sets_org ON guardrail_sets (organization_id);

-- Usage event 0.1.8: the rules that matched and what they could not read, never the text.
-- NULL when there is nothing to say, and for the events stored before this migration.
ALTER TABLE usage_events ADD COLUMN guardrails JSONB;
