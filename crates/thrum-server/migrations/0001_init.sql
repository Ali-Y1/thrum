-- cairn's first schema. States, roles, kinds and verdicts are stored as the snake_case
-- names of the protocol (schemas/*.json); the CHECKs keep the closed sets closed.

CREATE TABLE users (
    id            uuid PRIMARY KEY,
    email         text NOT NULL UNIQUE,
    name          text NOT NULL,
    -- NULL for a user who arrived through a product handoff and signs in by code only.
    password_hash text,
    is_admin      boolean NOT NULL DEFAULT false,
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE sessions (
    token_hash text PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);

CREATE TABLE login_codes (
    code_hash  text PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL,
    used_at    timestamptz
);

CREATE TABLE projects (
    id                     uuid PRIMARY KEY,
    key                    text NOT NULL UNIQUE CHECK (key ~ '^[A-Z][A-Z0-9]{1,9}$'),
    name                   text NOT NULL,
    workflow               jsonb NOT NULL,
    next_number            bigint NOT NULL DEFAULT 1,
    monthly_cap_usd_micros bigint NOT NULL DEFAULT 0 CHECK (monthly_cap_usd_micros >= 0),
    -- Kept in clear: the board must compute HMACs with them.
    webhook_secret         text NOT NULL,
    handoff_secret         text NOT NULL,
    -- Where jobs labelled `github` are dispatched: {repo, workflow, ref, token_env}.
    dispatch               jsonb,
    created_at             timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE organizations (
    id          uuid PRIMARY KEY,
    project_id  uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    name        text NOT NULL,
    external_id text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, name),
    UNIQUE (project_id, external_id)
);

CREATE TABLE memberships (
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role            text NOT NULL CHECK (role IN ('reporter', 'tester', 'staff')),
    organization_id uuid REFERENCES organizations (id),
    PRIMARY KEY (project_id, user_id),
    -- Staff see every organization; everyone else belongs to exactly one.
    CHECK ((role = 'staff') = (organization_id IS NULL))
);

CREATE TABLE repositories (
    id               uuid PRIMARY KEY,
    project_id       uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    name             text NOT NULL,
    url              text NOT NULL,
    github_full_name text,
    UNIQUE (project_id, name)
);

CREATE TABLE items (
    id               uuid PRIMARY KEY,
    project_id       uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    number           bigint NOT NULL,
    key              text NOT NULL UNIQUE,
    organization_id  uuid NOT NULL REFERENCES organizations (id),
    reporter_id      uuid REFERENCES users (id),
    kind             text NOT NULL CHECK (kind IN ('bug', 'feature', 'task')),
    title            text NOT NULL,
    body             text NOT NULL,
    state            text NOT NULL,
    contract         jsonb,
    labels           text[] NOT NULL DEFAULT '{}',
    context          jsonb NOT NULL DEFAULT '{}',
    released_version text,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, number)
);
CREATE INDEX items_by_project ON items (project_id, organization_id, created_at DESC);

CREATE TABLE item_links (
    item_id uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    kind    text NOT NULL,
    url     text NOT NULL,
    title   text,
    PRIMARY KEY (item_id, kind, url)
);

CREATE TABLE runners (
    id           uuid PRIMARY KEY,
    project_id   uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    name         text NOT NULL,
    kind         text NOT NULL CHECK (kind IN ('device', 'github')),
    labels       text[] NOT NULL DEFAULT '{}',
    token_hash   text NOT NULL UNIQUE,
    paused       boolean NOT NULL DEFAULT false,
    last_seen_at timestamptz,
    created_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, name)
);

CREATE TABLE jobs (
    id               uuid PRIMARY KEY,
    project_id       uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    item_id          uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    station          text NOT NULL,
    mode             text NOT NULL CHECK (mode IN ('gate', 'advisory')),
    step_index       int NOT NULL,
    from_state       text,
    to_state         text NOT NULL,
    runner_labels    text[] NOT NULL DEFAULT '{}',
    -- The job/v1 document; issued_at and deadline are rewritten when it is leased.
    payload          jsonb NOT NULL,
    status           text NOT NULL DEFAULT 'queued'
                     CHECK (status IN ('queued', 'leased', 'done', 'expired', 'cancelled')),
    runner_id        uuid REFERENCES runners (id) ON DELETE SET NULL,
    token_hash       text UNIQUE,
    lease_expires_at timestamptz,
    attempts         int NOT NULL DEFAULT 0,
    dispatched_at    timestamptz,
    created_at       timestamptz NOT NULL DEFAULT now(),
    finished_at      timestamptz
);
CREATE INDEX jobs_queued ON jobs (project_id, created_at) WHERE status = 'queued';
CREATE INDEX jobs_leased ON jobs (lease_expires_at) WHERE status = 'leased';

-- The move a gate holds: the item shows Moving until its gates pass or it is overridden.
CREATE TABLE pending_moves (
    item_id       uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    from_state    text NOT NULL,
    to_state      text NOT NULL,
    -- The Transition as it was when the move began, so a workflow edit cannot change it.
    transition    jsonb NOT NULL,
    gate_index    int NOT NULL,
    gate_job_id   uuid REFERENCES jobs (id) ON DELETE SET NULL,
    held_verdict  text,
    actor_kind    text NOT NULL,
    actor_user_id uuid REFERENCES users (id),
    started_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE job_files (
    job_id     uuid NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    name       text NOT NULL,
    media_type text NOT NULL,
    sha256     text NOT NULL,
    bytes      bigint NOT NULL,
    PRIMARY KEY (job_id, name)
);

CREATE TABLE artifacts (
    id              uuid PRIMARY KEY,
    job_id          uuid NOT NULL UNIQUE REFERENCES jobs (id),
    item_id         uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    station         text NOT NULL,
    verdict         text NOT NULL,
    payload         jsonb NOT NULL,
    cost_usd_micros bigint NOT NULL,
    tokens          bigint NOT NULL,
    flags           text[] NOT NULL DEFAULT '{}',
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX artifacts_spend ON artifacts (project_id, created_at);

-- The timeline. Comments are events too.
CREATE TABLE events (
    id            bigserial PRIMARY KEY,
    item_id       uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    kind          text NOT NULL,
    actor_kind    text NOT NULL,
    actor_user_id uuid REFERENCES users (id),
    data          jsonb NOT NULL DEFAULT '{}',
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX events_by_item ON events (item_id, id);

CREATE TABLE handoff_reports (
    project_id uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    report_id  text NOT NULL,
    item_id    uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, report_id)
);
