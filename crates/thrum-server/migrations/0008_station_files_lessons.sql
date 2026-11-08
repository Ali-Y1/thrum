-- ADR-0009: a project's own versions of its station definitions, the lessons its stations
-- learn from feedback, and the search that finds related items.

-- Each edit of a station's definition is a new version; a NULL body returns to the built-in
-- definition.
CREATE TABLE station_definitions (
    project_id uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    station    text NOT NULL,
    version    int NOT NULL CHECK (version > 0),
    body       text CHECK (body IS NULL OR btrim(body) <> ''),
    created_by uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, station, version)
);

-- A rule a station follows in this project. Proposed by a run that carried feedback, or
-- written by staff; only an active one reaches a station.
CREATE TABLE station_lessons (
    id          uuid PRIMARY KEY,
    project_id  uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    station     text NOT NULL,
    text        text NOT NULL CHECK (btrim(text) <> ''),
    status      text NOT NULL CHECK (status IN ('proposed', 'active', 'rejected', 'retired')),
    item_id     uuid REFERENCES items (id) ON DELETE SET NULL,
    artifact_id uuid REFERENCES artifacts (id) ON DELETE SET NULL,
    -- The feedback the lesson was drawn from.
    feedback    text,
    created_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    decided_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    decided_at  timestamptz
);
CREATE INDEX station_lessons_by_station ON station_lessons (project_id, station, status);

-- The lessons a job carried, so a lesson that harms can be found.
ALTER TABLE jobs ADD COLUMN lesson_ids uuid[] NOT NULL DEFAULT '{}';

-- Related items: full-text search over title and body.
ALTER TABLE items ADD COLUMN search tsvector GENERATED ALWAYS AS (
    to_tsvector('simple', coalesce(title, '') || ' ' || coalesce(body, ''))
) STORED;
CREATE INDEX items_search ON items USING gin (search);
