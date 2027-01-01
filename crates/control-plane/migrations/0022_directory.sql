-- Phase 10.3: people and groups sent by the company directory over SCIM 2.0 (ADR-0068,
-- docs/spec/scim.md). Whether a person has access stays in `organization_members`: nothing
-- here says "active", so the two can never disagree.
CREATE TABLE directories (
    organization_id      TEXT PRIMARY KEY REFERENCES organizations(id) ON DELETE CASCADE,
    id                   TEXT NOT NULL UNIQUE,
    display_name         TEXT NOT NULL,
    -- [{group, roles, projects}]: what a group gives, by its name.
    group_role_mappings  JSONB NOT NULL DEFAULT '[]'::jsonb,
    revision             BIGINT NOT NULL DEFAULT 1,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- No expiry: an expired token would silently stop the exits. Revoking deletes the row.
CREATE TABLE directory_tokens (
    id               TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL REFERENCES directories(organization_id) ON DELETE CASCADE,
    token_hash       TEXT NOT NULL UNIQUE,
    prefix           TEXT NOT NULL,
    last_four        TEXT NOT NULL,
    created_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at     TIMESTAMPTZ,
    last_used_ip     TEXT
);
CREATE INDEX directory_tokens_org ON directory_tokens (organization_id);

-- A row here means that the directory manages the member.
CREATE TABLE directory_users (
    organization_id  TEXT NOT NULL REFERENCES directories(organization_id) ON DELETE CASCADE,
    user_id          TEXT NOT NULL,
    user_name        TEXT NOT NULL,
    external_id      TEXT,
    display_name     TEXT,
    name             JSONB NOT NULL DEFAULT '{}'::jsonb,
    emails           JSONB NOT NULL DEFAULT '[]'::jsonb,
    -- The last active administrator keeps the role although no group gives it, until
    -- there is another one.
    admin_held       BOOLEAN NOT NULL DEFAULT false,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (organization_id, user_id),
    FOREIGN KEY (organization_id, user_id)
        REFERENCES organization_members (organization_id, user_id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX directory_users_user_name ON directory_users (organization_id, lower(user_name));
CREATE INDEX directory_users_external_id ON directory_users (organization_id, external_id);

CREATE TABLE directory_groups (
    id               TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL REFERENCES directories(organization_id) ON DELETE CASCADE,
    display_name     TEXT NOT NULL,
    external_id      TEXT,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, id)
);
CREATE UNIQUE INDEX directory_groups_name ON directory_groups (organization_id, lower(display_name));

CREATE TABLE directory_group_members (
    organization_id  TEXT NOT NULL,
    group_id         TEXT NOT NULL,
    user_id          TEXT NOT NULL,
    PRIMARY KEY (group_id, user_id),
    FOREIGN KEY (organization_id, group_id)
        REFERENCES directory_groups (organization_id, id) ON DELETE CASCADE,
    FOREIGN KEY (organization_id, user_id)
        REFERENCES directory_users (organization_id, user_id) ON DELETE CASCADE
);
CREATE INDEX directory_group_members_user ON directory_group_members (organization_id, user_id);
