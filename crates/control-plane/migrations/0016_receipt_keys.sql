-- Signed receipts (ADR-0061, phase 9.1): the public keys the nodes sign receipts with.
-- The private part never leaves the node. Rows are never deleted: whoever kept a receipt
-- verifies it with its key years later.
CREATE TABLE receipt_keys (
    -- RFC 7638 thumbprint of the public key.
    kid                TEXT PRIMARY KEY,
    -- Raw Ed25519 public key, 32 bytes.
    public_key         BYTEA NOT NULL,
    node_id            TEXT NOT NULL REFERENCES nodes(id),
    -- clock_timestamp(), not now(): read under the lock on the node, so a key is never
    -- retired before it was registered.
    registered_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    -- Replaced, or its node was revoked: older receipts stay valid.
    retired_at         TIMESTAMPTZ,
    -- Possibly copied: no receipt of this key is valid, whatever its date.
    revoked_at         TIMESTAMPTZ,
    revocation_reason  TEXT CHECK (revocation_reason IN ('compromised', 'unspecified')),
    CHECK ((revoked_at IS NULL) = (revocation_reason IS NULL)),
    CHECK (revoked_at IS NULL OR retired_at IS NOT NULL)
);
-- A node signs with one key at a time.
CREATE UNIQUE INDEX receipt_keys_active ON receipt_keys (node_id) WHERE retired_at IS NULL;
CREATE INDEX receipt_keys_newest ON receipt_keys (registered_at DESC, kid DESC);

-- An administrator asked for a new key; the node creates it at its next snapshot request.
ALTER TABLE nodes ADD COLUMN receipt_key_rotation_requested BOOLEAN NOT NULL DEFAULT false;

-- Usage event 0.1.7: the signed receipt as the client got it. NULL when the node did not
-- sign, and for the events stored before this migration.
ALTER TABLE usage_events ADD COLUMN signed_receipt TEXT;
