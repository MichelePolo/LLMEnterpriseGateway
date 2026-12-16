-- Provider health (ADR-0028): the ledger keeps the attempts of every event as they
-- arrive (`deployment_id`, `status`, `error_category`), next to their count. Events stored
-- before this migration have none and do not count.
ALTER TABLE usage_events ADD COLUMN attempt_details JSONB;
