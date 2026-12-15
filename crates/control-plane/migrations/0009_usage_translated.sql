-- Translated answers (docs/spec/canonical-mappings.md#responses-servito-da-unaltra-famiglia):
-- the usage event marks them (`translated`, schema 0.1.2), the aggregates count them.
ALTER TABLE usage_events ADD COLUMN translated BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE usage_hourly ADD COLUMN translated BIGINT NOT NULL DEFAULT 0;
ALTER TABLE usage_daily ADD COLUMN translated BIGINT NOT NULL DEFAULT 0;
