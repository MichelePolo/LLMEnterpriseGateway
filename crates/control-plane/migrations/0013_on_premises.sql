-- Models hosted in house (ADR-0039): `resource.local` of the access policies becomes
-- `providers.on_premises AND NOT deployments.remote_execution`.

-- Existing providers keep the family rule of before, openai_compatible included, so that
-- no policy changes behaviour with the migration.
ALTER TABLE providers ADD COLUMN on_premises BOOLEAN;
UPDATE providers SET on_premises = family IN ('openai_compatible', 'ollama', 'vllm', 'lmstudio');
ALTER TABLE providers ALTER COLUMN on_premises SET NOT NULL;
-- The vendor families are never hosted in house.
ALTER TABLE providers ADD CONSTRAINT providers_vendor_not_on_premises
    CHECK (NOT on_premises OR family IN ('openai_compatible', 'ollama', 'vllm', 'lmstudio'));

-- The model runs outside even though its provider is in house, like the cloud models of
-- Ollama.
ALTER TABLE deployments ADD COLUMN remote_execution BOOLEAN NOT NULL DEFAULT false;
