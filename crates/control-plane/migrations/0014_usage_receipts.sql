-- Receipts (ADR-0054, phase 8.1): usage event 0.1.4 carries the constraints of the
-- request, its warnings and `local` on each attempt, which stays in attempt_details.
-- `local` here is the receipt's: true only if every attempt went to a destination hosted
-- on premises, true with none; NULL when an attempt does not say it (events before 0.1.4)
-- and for the events stored before this migration. `GET /usage/receipts` filters on it.
ALTER TABLE usage_events ADD COLUMN constraints JSONB;
ALTER TABLE usage_events ADD COLUMN warnings JSONB;
ALTER TABLE usage_events ADD COLUMN local BOOLEAN;
