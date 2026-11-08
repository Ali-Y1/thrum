-- ADR-0023: secrets staff set in the board. A value is sealed with AES-256-GCM under the
-- host's CAIRN_SECRETS_KEY and never read back by any endpoint; only the jobs of the station
-- kinds it names receive it, as environment variables of that run.
CREATE TABLE secrets (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- None: every project of the org. A project's own secret wins over the org's of that name.
    project_id  uuid,
    name        text NOT NULL CHECK (name ~ '^[A-Z][A-Z0-9_]{0,63}$'),
    -- AES-256-GCM of the value, with its 12-byte nonce; the org, project and name are the
    -- associated data, so a value moved to another row does not open.
    ciphertext  bytea NOT NULL,
    nonce       bytea NOT NULL CHECK (length(nonce) = 12),
    -- The first 8 hex digits of SHA-256 of the key that sealed it: a changed key is named,
    -- not mistaken for a broken value.
    key_id      text NOT NULL,
    -- The station kinds whose jobs receive it; none: the board's own (a GitHub token).
    stations    text[] NOT NULL DEFAULT '{}',
    -- A job claimed into a person's own session receives it too.
    sessions    boolean NOT NULL DEFAULT false,
    set_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    set_at      timestamptz NOT NULL DEFAULT now(),
    created_at  timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (project_id, org_id) REFERENCES projects (id, org_id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX secrets_by_name
    ON secrets (org_id, coalesce(project_id, '00000000-0000-0000-0000-000000000000'::uuid), name);

-- What happened to an org's settings, beside the items' timelines: secrets set, rotated,
-- deleted and delivered, the webhook secret shown or rotated. Names only, never a value.
CREATE TABLE org_events (
    id            bigserial PRIMARY KEY,
    org_id        uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    kind          text NOT NULL,
    actor_kind    text NOT NULL,
    actor_user_id uuid REFERENCES users (id) ON DELETE SET NULL,
    data          jsonb NOT NULL DEFAULT '{}',
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX org_events_by_org ON org_events (org_id, id DESC);

-- The webhook and handoff secrets were shown once, at the org's creation. An org made before
-- these columns may show each once more; a new or rotated one counts as shown.
ALTER TABLE orgs ADD COLUMN webhook_secret_shown boolean NOT NULL DEFAULT false;
ALTER TABLE orgs ADD COLUMN handoff_secret_shown boolean NOT NULL DEFAULT false;
