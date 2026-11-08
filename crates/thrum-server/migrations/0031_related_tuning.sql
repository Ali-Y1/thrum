-- ADR-0042: related items tune themselves. A periodic run has a text model judge whether the
-- candidate pairs of recently changed items are related (`judge` marks), scores the search at
-- each floor, with and without shared identifiers first, and proposes the best setting when it
-- beats the current one; staff accept or reject it. Nobody sees the related items any more.
ALTER TABLE related_marks DROP CONSTRAINT related_marks_source_check;
ALTER TABLE related_marks ADD CONSTRAINT related_marks_source_check
    CHECK (source IN ('staff', 'duplicate', 'cited', 'import', 'judge'));

-- What an org's related items are found with, once a proposal was accepted; until then the
-- board's own (`THRUM_EMBEDDINGS_MIN_SIMILARITY`, identifiers first).
CREATE TABLE related_settings (
    org_id             uuid PRIMARY KEY REFERENCES orgs (id) ON DELETE CASCADE,
    min_similarity     double precision NOT NULL CHECK (min_similarity BETWEEN -1 AND 1),
    identifiers_first  boolean NOT NULL,
    updated_by         uuid REFERENCES users (id) ON DELETE SET NULL,
    updated_at         timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE related_tunings (
    id                    uuid PRIMARY KEY,
    org_id                uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    status                text NOT NULL DEFAULT 'running'
                          CHECK (status IN ('running', 'proposed', 'no_better', 'failed',
                                            'accepted', 'rejected', 'stale')),
    started_at            timestamptz NOT NULL DEFAULT now(),
    finished_at           timestamptz,
    -- Progress: the items to judge and those judged so far.
    to_judge              int NOT NULL DEFAULT 0,
    judged                int NOT NULL DEFAULT 0,
    cost_usd_micros       bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    -- The setting it ran against, and the one it proposes.
    base_min_similarity   double precision NOT NULL,
    base_identifiers      boolean NOT NULL,
    min_similarity        double precision,
    identifiers_first     boolean,
    -- The eval's score of the setting it ran against (`base`), the best (`best`) and every one
    -- tried (`all`, best first).
    scores                jsonb NOT NULL DEFAULT '{}',
    -- Moves with the progress: a running tuning that has not moved in a while was stopped.
    beat_at               timestamptz NOT NULL DEFAULT now(),
    cause                 text,
    decided_by            uuid REFERENCES users (id) ON DELETE SET NULL,
    decided_at            timestamptz
);
CREATE INDEX related_tunings_by_org ON related_tunings (org_id, started_at DESC);
-- One running tuning per org.
CREATE UNIQUE INDEX related_tunings_one_running ON related_tunings (org_id) WHERE status = 'running';
