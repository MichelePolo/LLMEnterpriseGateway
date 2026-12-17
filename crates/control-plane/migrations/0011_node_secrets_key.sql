-- Provider credentials in the snapshot (ADR-0032): the key with which each node opens
-- `secrets`, derived from its token when the node is created (the only time the control
-- plane sees the token) and sealed with the master key, context `node-secrets-key:<id>`.
-- Nodes created before have none: they must be registered again to read credentials.
ALTER TABLE nodes ADD COLUMN secrets_key_enc BYTEA;
