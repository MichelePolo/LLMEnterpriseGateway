-- The content of the configuration versions (ADR-0066, phase 10.1): the configuration of an
-- organization without secrets, keys and members (spec/schemas/configuration/0.1). Equal
-- documents are kept once: a version that only changes a key points to the one before.
CREATE TABLE config_documents (
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    digest           TEXT NOT NULL,
    body             JSONB NOT NULL,
    PRIMARY KEY (organization_id, digest)
);

-- NULL for the versions created before this migration: they have no content.
ALTER TABLE config_versions ADD COLUMN document_digest TEXT;
ALTER TABLE config_versions ADD COLUMN rolled_back_from BIGINT;
ALTER TABLE config_versions ADD CONSTRAINT config_versions_document
    FOREIGN KEY (organization_id, document_digest)
    REFERENCES config_documents (organization_id, digest);
