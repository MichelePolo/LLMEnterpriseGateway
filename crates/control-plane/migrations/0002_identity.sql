-- Phase 6.3: identity and permissions (ADR-0022). OIDC identity providers per
-- organization, identities (issuer, sub), console sessions, members with project roles,
-- invitations.

ALTER TABLE users ADD COLUMN last_login_at TIMESTAMPTZ;

-- Membership in an organization, with or without organization roles. The roles of 6.1
-- stay in `memberships` (one row per role); a member with only project roles has a row
-- here and none there.
CREATE TABLE organization_members (
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    user_id          TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    payload_reader   BOOLEAN NOT NULL DEFAULT false,
    revision         BIGINT NOT NULL DEFAULT 1,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (organization_id, user_id)
);
INSERT INTO organization_members (organization_id, user_id)
    SELECT DISTINCT organization_id, user_id FROM memberships;
ALTER TABLE memberships
    ADD CONSTRAINT memberships_member FOREIGN KEY (organization_id, user_id)
    REFERENCES organization_members (organization_id, user_id) ON DELETE CASCADE;

CREATE TABLE project_members (
    organization_id  TEXT NOT NULL,
    project_id       TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id          TEXT NOT NULL,
    role             TEXT NOT NULL CHECK (role IN ('project_admin', 'project_member', 'project_viewer')),
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, user_id),
    FOREIGN KEY (organization_id, user_id)
        REFERENCES organization_members (organization_id, user_id) ON DELETE CASCADE
);
CREATE INDEX project_members_user ON project_members (organization_id, user_id);

CREATE TABLE identity_providers (
    id                     TEXT PRIMARY KEY,
    organization_id        TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    kind                   TEXT NOT NULL CHECK (kind IN ('google', 'oidc')),
    display_name           TEXT NOT NULL,
    issuer                 TEXT NOT NULL,
    client_id              TEXT NOT NULL,
    -- AES-256-GCM with the master key; never returned by the API.
    client_secret_enc      BYTEA NOT NULL,
    client_secret_last_four TEXT NOT NULL,
    client_secret_updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    scopes                 JSONB NOT NULL,
    allowed_email_domains  JSONB NOT NULL,
    group_role_mappings    JSONB NOT NULL DEFAULT '[]'::jsonb,
    enabled                BOOLEAN NOT NULL DEFAULT true,
    revision               BIGINT NOT NULL DEFAULT 1,
    created_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at             TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX identity_providers_org ON identity_providers (organization_id, id);

-- A person is the pair (issuer, sub), never the email (docs/security.md).
CREATE TABLE user_identities (
    issuer                TEXT NOT NULL,
    subject               TEXT NOT NULL,
    user_id               TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    identity_provider_id  TEXT REFERENCES identity_providers(id) ON DELETE SET NULL,
    email_at_link         TEXT NOT NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_login_at         TIMESTAMPTZ,
    PRIMARY KEY (issuer, subject)
);
CREATE INDEX user_identities_user ON user_identities (user_id);

-- OIDC logins in progress: state, nonce and PKCE verifier, for ten minutes. The state
-- is stored only as a hash; `browser_hash` binds the login to the browser that started
-- it (a short cookie), against login CSRF.
CREATE TABLE login_requests (
    state_hash            TEXT PRIMARY KEY,
    browser_hash          TEXT NOT NULL,
    identity_provider_id  TEXT NOT NULL REFERENCES identity_providers(id) ON DELETE CASCADE,
    nonce                 TEXT NOT NULL,
    pkce_verifier_enc     BYTEA NOT NULL,
    return_to             TEXT NOT NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at            TIMESTAMPTZ NOT NULL
);

-- Console sessions after an OIDC login: an opaque cookie, stored only as a hash.
-- A session is bound to the organization of the identity provider that created it.
CREATE TABLE sessions (
    id                    TEXT PRIMARY KEY,
    token_hash            TEXT NOT NULL UNIQUE,
    user_id               TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    organization_id       TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    identity_provider_id  TEXT REFERENCES identity_providers(id) ON DELETE CASCADE,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at            TIMESTAMPTZ NOT NULL,
    last_seen_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at            TIMESTAMPTZ,
    ip                    TEXT,
    user_agent            TEXT
);
CREATE INDEX sessions_user ON sessions (user_id);

CREATE TABLE invitations (
    id               TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    email            TEXT NOT NULL,
    roles            JSONB NOT NULL DEFAULT '[]'::jsonb,
    projects         JSONB NOT NULL DEFAULT '[]'::jsonb,
    status           TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'accepted', 'cancelled')),
    expires_at       TIMESTAMPTZ NOT NULL,
    created_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    accepted_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- At most one pending invitation per email and organization.
CREATE UNIQUE INDEX invitations_pending ON invitations (organization_id, email) WHERE status = 'pending';

-- Idempotency keys belong to an access token or, from now on, to a console session.
COMMENT ON COLUMN idempotency_keys.token_id IS 'access token id or session id';
