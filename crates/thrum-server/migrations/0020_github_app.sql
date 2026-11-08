-- ADR-0026: an org connects to GitHub by installing the board's GitHub App on a GitHub account;
-- the board then calls GitHub for that account's repositories with short-lived installation
-- tokens instead of a person's token. One row per installation; an installation belongs to one
-- org, and an org has at most one per GitHub account.
CREATE TABLE github_installations (
    installation_id      bigint PRIMARY KEY,
    org_id               uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- The GitHub account the app is installed on, and whether it is an Organization or a User.
    account_login        text NOT NULL,
    account_type         text NOT NULL,
    -- `all` or `selected`; the repositories it reaches, `owner/name`, as last listed.
    repository_selection text NOT NULL CHECK (repository_selection IN ('all', 'selected')),
    repositories         text[] NOT NULL DEFAULT '{}',
    -- Suspended on GitHub: the board uses no token of it until it is unsuspended.
    suspended_at         timestamptz,
    connected_by         uuid REFERENCES users (id) ON DELETE SET NULL,
    connected_at         timestamptz NOT NULL DEFAULT now(),
    updated_at           timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX github_installations_by_account
    ON github_installations (org_id, lower(account_login));

-- A repository GitHub would not let the board read is recorded on its row and shown to staff,
-- instead of stopping the reads of the org's other repositories. Cleared by the next good read.
ALTER TABLE repositories ADD COLUMN sync_error text;
ALTER TABLE repositories ADD COLUMN sync_error_at timestamptz;
