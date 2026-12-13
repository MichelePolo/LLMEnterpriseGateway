-- Linking an existing account by email is safe only from a provider whose assertions the
-- installation trusts: Google (it owns the email it verifies) or one an installation admin
-- configured. Providers configured by an organization admin may link only accounts that
-- belong to their organization alone (docs/spec/admin-api.md, security rules).
ALTER TABLE identity_providers
    ADD COLUMN created_by_installation_admin BOOLEAN NOT NULL DEFAULT false;
