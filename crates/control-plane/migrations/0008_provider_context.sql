-- The context a self-hosted server gives models that do not fix their own
-- (docs/spec/inference-api.md#finestra-di-contesto). NULL: unknown.
ALTER TABLE providers ADD COLUMN default_context_window BIGINT
    CHECK (default_context_window IS NULL OR default_context_window > 0);
