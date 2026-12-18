-- Signing key of the console chat tokens (ADR-0036): Ed25519, sealed with the master key
-- (context `chat-token-key:<id>`), separate from the snapshot signing key. Created at the
-- first start that finds it missing; the public key travels in the snapshot.
ALTER TABLE installation
    ADD COLUMN chat_key_id TEXT,
    ADD COLUMN chat_key_enc BYTEA,
    ADD COLUMN chat_public_key BYTEA;
