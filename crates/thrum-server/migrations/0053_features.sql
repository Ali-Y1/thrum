-- ADR-0074: the features each project repository defines in `.thrum/features/`, as the board
-- last read them from its default branch, and what verify proved of each sub-feature.
-- ADR-0075: a project's doctor, and a job that waits until a time before it is leased.
-- ADR-0076: the upkeep runs that keep the feature files honest.

-- One row per repository the board read features from: the commit, and what went wrong.
CREATE TABLE feature_sources (
    repository_id   uuid PRIMARY KEY REFERENCES repositories (id) ON DELETE CASCADE,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    -- The default branch and the commit of it the features were read at; NULL before a read
    -- succeeded.
    branch          text,
    sha             text,
    read_at         timestamptz,
    -- What started the last read: `push`, `refresh`, `lazy`.
    trigger         text CHECK (trigger IN ('push', 'refresh', 'lazy')),
    -- The last read's error; the features of the last good read stand.
    error           text,
    error_at        timestamptz,
    -- The index (`README.md`) and its problems ([{ line, message }]).
    readme          text,
    readme_problems jsonb NOT NULL DEFAULT '[]',
    -- What of the directory was not read ([string]).
    ignored         jsonb NOT NULL DEFAULT '[]',
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX feature_sources_by_project ON feature_sources (project_id);

-- One row per feature file: its text, the parsed sections when it has no problem, its problems.
CREATE TABLE features (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    repository_id   uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    slug            text NOT NULL CHECK (slug ~ '^[a-z0-9][a-z0-9-]{0,63}$'),
    path            text NOT NULL,
    text            text NOT NULL,
    -- The `Feature` (docs/api.md), NULL when the file has problems.
    parsed          jsonb,
    -- [{ line, message }], [string].
    problems        jsonb NOT NULL DEFAULT '[]',
    warnings        jsonb NOT NULL DEFAULT '[]',
    source_sha      text NOT NULL,
    read_at         timestamptz NOT NULL DEFAULT now(),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (repository_id, slug)
);
CREATE INDEX features_by_project ON features (project_id);

-- One row per verify artifact that reported features: its notes and what did not hold.
CREATE TABLE feature_runs (
    artifact_id     uuid PRIMARY KEY REFERENCES artifacts (id) ON DELETE CASCADE,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    item_id         uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    job_id          uuid REFERENCES jobs (id) ON DELETE SET NULL,
    -- [{ feature, repository?, kind: gotcha | drift, text }], [string].
    notes           jsonb NOT NULL DEFAULT '[]',
    left_out        jsonb NOT NULL DEFAULT '[]',
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX feature_runs_by_item ON feature_runs (item_id, created_at DESC);

-- Every sub-feature result a verify reported; the last per sub-feature is the latest row.
-- Keyed by the repository and the feature's slug, not the feature's row: a file read again
-- keeps its results.
CREATE TABLE feature_results (
    id              bigserial PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    repository_id   uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    feature         text NOT NULL,
    sub_feature     text NOT NULL,
    status          text NOT NULL CHECK (status IN ('proved', 'failed', 'unreachable', 'not_run')),
    item_id         uuid REFERENCES items (id) ON DELETE SET NULL,
    job_id          uuid REFERENCES jobs (id) ON DELETE SET NULL,
    artifact_id     uuid REFERENCES artifacts (id) ON DELETE CASCADE,
    entry_points    text[] NOT NULL DEFAULT '{}',
    -- [{ name, media_type, sha256, bytes }]: the artifact's files it names.
    evidence        jsonb NOT NULL DEFAULT '[]',
    requests        text[] NOT NULL DEFAULT '{}',
    second_view     text,
    reason          text,
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX feature_results_last
    ON feature_results (repository_id, feature, sub_feature, created_at DESC, id DESC);
CREATE INDEX feature_results_by_artifact ON feature_results (artifact_id);

-- ADR-0075: per repository name, { url, pointer, label? }.
ALTER TABLE projects ADD COLUMN doctor jsonb NOT NULL DEFAULT '{}';
-- A queued job is leased no sooner than this (verify waiting for a deploy).
ALTER TABLE jobs ADD COLUMN not_before timestamptz;

-- ADR-0076: upkeep runs, beside the surveys, on their own schedule settings.
ALTER TABLE feature_maps ADD COLUMN upkeep jsonb NOT NULL DEFAULT '{}';
ALTER TABLE feature_maps ADD COLUMN upkeep_next_at timestamptz;
CREATE INDEX feature_maps_upkeep_due ON feature_maps (upkeep_next_at)
    WHERE upkeep_next_at IS NOT NULL;

CREATE TABLE feature_upkeeps (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    task_id         uuid REFERENCES board_tasks (id) ON DELETE SET NULL,
    trigger         text NOT NULL CHECK (trigger IN ('schedule', 'manual')),
    started_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    status          text NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued', 'running', 'done', 'failed', 'expired', 'skipped')),
    -- What it ended with, once it reported.
    outcome         text CHECK (outcome IN ('clean', 'changed', 'blocked')),
    summary         text,
    report          text,
    -- The draft pull requests it opened ([{ repository, url, branch }]).
    pull_requests   jsonb NOT NULL DEFAULT '[]',
    -- What it found for staff to file ([{ feature?, repository?, text, source? }]).
    findings        jsonb NOT NULL DEFAULT '[]',
    cost_usd_micros bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    cause           text,
    reported_at     timestamptz,
    started_at      timestamptz,
    finished_at     timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX feature_upkeeps_by_project ON feature_upkeeps (project_id, created_at DESC);
CREATE INDEX feature_upkeeps_by_task ON feature_upkeeps (task_id);

ALTER TABLE board_tasks DROP CONSTRAINT board_tasks_kind_check;
ALTER TABLE board_tasks ADD CONSTRAINT board_tasks_kind_check
    CHECK (kind IN ('related_judge', 'routine', 'connection_check', 'feature_survey',
                    'feature_upkeep'));
