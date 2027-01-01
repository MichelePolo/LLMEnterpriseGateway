-- Phase 10.3: a person who leaves is deactivated, not removed (ADR-0068). Every check of a
-- role looks at this column: a row in `memberships` alone gives no access.
ALTER TABLE organization_members ADD COLUMN deactivated_at TIMESTAMPTZ;

-- The working keys a person created, shown next to who left.
CREATE INDEX api_keys_created_by ON api_keys (organization_id, created_by);
