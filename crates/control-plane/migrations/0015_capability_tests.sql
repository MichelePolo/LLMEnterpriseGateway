-- Capability tests (ADR-0056, docs/spec/capability-tests.md): every run, and the latest
-- outcome of each capability of a deployment. Tests are not configuration: they create no
-- configuration version, and go with their deployment.

CREATE TABLE capability_tests (
    id                     TEXT PRIMARY KEY,
    organization_id        TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    provider_id            TEXT NOT NULL,
    deployment_id          TEXT NOT NULL REFERENCES deployments(id) ON DELETE CASCADE,
    -- The provider as the test saw it at launch: its outcomes go stale when it changes.
    provider_family        TEXT NOT NULL,
    provider_address       TEXT,
    -- The deployment's at launch, then the one the node reports.
    upstream_model         TEXT NOT NULL,
    suite_version          TEXT NOT NULL,
    probes                 JSONB NOT NULL,
    colors                 JSONB,
    -- The default project of the organization, which the usage events take.
    project_id             TEXT NOT NULL,
    -- The first snapshot that publishes the deployment as the test saw it.
    snapshot_version       BIGINT NOT NULL,
    estimate               JSONB,
    max_cost               JSONB,
    -- The node chosen with `node_id` at launch (`pinned`), or the one that took the test.
    node_id                TEXT,
    pinned                 BOOLEAN NOT NULL DEFAULT false,
    state                  TEXT NOT NULL DEFAULT 'queued'
                               CHECK (state IN ('queued', 'running', 'completed', 'expired')),
    created_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by             TEXT NOT NULL,
    started_at             TIMESTAMPTZ,
    expires_at             TIMESTAMPTZ,
    completed_at           TIMESTAMPTZ,
    results                JSONB,
    cost                   JSONB,
    gateway_version        TEXT,
    node_snapshot_version  BIGINT
);
CREATE INDEX capability_tests_org ON capability_tests (organization_id, id);
CREATE INDEX capability_tests_open ON capability_tests (state, id) WHERE state IN ('queued', 'running');
-- One test at a time per deployment.
CREATE UNIQUE INDEX capability_tests_active ON capability_tests (deployment_id)
    WHERE state IN ('queued', 'running');

CREATE TABLE observed_capabilities (
    deployment_id     TEXT NOT NULL REFERENCES deployments(id) ON DELETE CASCADE,
    capability        TEXT NOT NULL,
    organization_id   TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    outcome           TEXT NOT NULL CHECK (outcome IN ('passed', 'failed', 'inconclusive')),
    code              TEXT NOT NULL,
    test_id           TEXT NOT NULL,
    tested_at         TIMESTAMPTZ NOT NULL,
    suite_version     TEXT NOT NULL,
    upstream_model    TEXT NOT NULL,
    provider_id       TEXT NOT NULL,
    provider_family   TEXT NOT NULL,
    provider_address  TEXT,
    PRIMARY KEY (deployment_id, capability)
);
