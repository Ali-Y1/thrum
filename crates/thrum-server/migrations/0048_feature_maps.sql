-- ADR-0066: each project's feature map: one entry per screen of its app (how to reach it, what it
-- shows and offers), kept current by verify runs and surveys and edited by staff. A field staff
-- changed is theirs (`staff_fields`): a run that sees it otherwise leaves a proposal beside it.
-- Every change is a row of `feature_map_changes` under the map's next version.
CREATE TABLE feature_maps (
    project_id      uuid PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- Grows by one with every change of the map.
    version         int NOT NULL DEFAULT 0 CHECK (version >= 0),
    -- The survey's settings (docs/api.md `SurveySettings`).
    survey          jsonb NOT NULL DEFAULT '{}',
    -- When the schedule next starts a survey; NULL: by hand only.
    survey_next_at  timestamptz,
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX feature_maps_due ON feature_maps (survey_next_at) WHERE survey_next_at IS NOT NULL;

-- A survey: a board task that walks the project's app with the browser, navigation only.
CREATE TABLE feature_surveys (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    task_id         uuid REFERENCES board_tasks (id) ON DELETE SET NULL,
    trigger         text NOT NULL CHECK (trigger IN ('schedule', 'manual')),
    started_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    status          text NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued', 'running', 'done', 'failed', 'expired', 'skipped')),
    summary         text,
    report          text,
    seen            int NOT NULL DEFAULT 0,
    added           int NOT NULL DEFAULT 0,
    stale           int NOT NULL DEFAULT 0,
    proposed        int NOT NULL DEFAULT 0,
    cost_usd_micros bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    cause           text,
    reported_at     timestamptz,
    started_at      timestamptz,
    finished_at     timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX feature_surveys_by_project ON feature_surveys (project_id, created_at DESC);
CREATE INDEX feature_surveys_by_task ON feature_surveys (task_id);

-- The pictures a survey's runner uploaded, named by its report's screens.
CREATE TABLE feature_survey_files (
    survey_id   uuid NOT NULL REFERENCES feature_surveys (id) ON DELETE CASCADE,
    name        text NOT NULL,
    media_type  text NOT NULL,
    sha256      text NOT NULL,
    bytes       bigint NOT NULL CHECK (bytes >= 0),
    PRIMARY KEY (survey_id, name)
);

CREATE TABLE feature_map_entries (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    slug            text NOT NULL CHECK (slug ~ '^[a-z0-9][a-z0-9-]{0,63}$'),
    title           text NOT NULL CHECK (btrim(title) <> ''),
    area            text,
    url             text,
    menu            text[] NOT NULL DEFAULT '{}',
    summary         text,
    notes           text,
    fields          text[] NOT NULL DEFAULT '{}',
    actions         text[] NOT NULL DEFAULT '{}',
    shortcuts       jsonb NOT NULL DEFAULT '[]',
    api             jsonb NOT NULL DEFAULT '[]',
    -- The latest run's picture of it: { name, media_type, sha256, bytes }.
    screenshot      jsonb,
    status          text NOT NULL DEFAULT 'seen' CHECK (status IN ('seen', 'stale')),
    status_reason   text,
    -- The fields staff changed: a run does not overwrite them.
    staff_fields    text[] NOT NULL DEFAULT '{}',
    -- What a run saw of a staff field: { field: { value, item_id?, survey_id?, at } }.
    proposals       jsonb NOT NULL DEFAULT '{}',
    seen_at         timestamptz,
    seen_job_id     uuid REFERENCES jobs (id) ON DELETE SET NULL,
    seen_item_id    uuid REFERENCES items (id) ON DELETE SET NULL,
    seen_survey_id  uuid REFERENCES feature_surveys (id) ON DELETE SET NULL,
    edited_by       uuid REFERENCES users (id) ON DELETE SET NULL,
    edited_at       timestamptz,
    -- The map's version at its last change.
    version         int NOT NULL CHECK (version > 0),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, slug)
);

CREATE TABLE feature_map_changes (
    id          bigserial PRIMARY KEY,
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id  uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    version     int NOT NULL CHECK (version > 0),
    slug        text NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('created', 'updated', 'seen', 'stale', 'proposed',
                                              'edited', 'accepted', 'dismissed', 'marked',
                                              'deleted')),
    -- What it set; a deleted entry's last content.
    fields      jsonb NOT NULL DEFAULT '{}',
    by_user     uuid REFERENCES users (id) ON DELETE SET NULL,
    job_id      uuid REFERENCES jobs (id) ON DELETE SET NULL,
    item_id     uuid REFERENCES items (id) ON DELETE SET NULL,
    survey_id   uuid REFERENCES feature_surveys (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX feature_map_changes_by_entry ON feature_map_changes (project_id, slug, id DESC);
CREATE INDEX feature_map_changes_by_project ON feature_map_changes (project_id, id DESC);

ALTER TABLE board_tasks DROP CONSTRAINT board_tasks_kind_check;
ALTER TABLE board_tasks ADD CONSTRAINT board_tasks_kind_check
    CHECK (kind IN ('related_judge', 'routine', 'connection_check', 'feature_survey'));
