-- ADR-0088: each finding of a review artifact, one row per finding, with what became of it once
-- its pull request ended. `outcome` is the board's judgment (null while open); a wrong mark is
-- staff's and overrides it without erasing it.
CREATE TABLE review_findings (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    item_id         uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    artifact_id     uuid NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    ordinal         int NOT NULL CHECK (ordinal >= 1),
    reviewed_at     timestamptz NOT NULL,
    severity        text NOT NULL CHECK (severity IN ('blocking', 'major', 'minor', 'nit')),
    repository      text,
    file            text NOT NULL,
    line            int CHECK (line >= 1),
    finding         jsonb NOT NULL,
    verification    text GENERATED ALWAYS AS (finding -> 'verification' ->> 'result') STORED,
    pull_url        text,
    reviewed_head   text,
    pull_end        text CHECK (pull_end IN ('merged', 'closed')),
    pull_ended_at   timestamptz,
    final_head      text,
    outcome         text CHECK (outcome IN ('fixed', 'ignored', 'dropped', 'unknown')),
    basis           text CHECK (basis IN ('window_changed', 'window_kept', 'file_changed',
                                          'file_kept', 'file_gone', 'unreadable',
                                          'no_pull_request')),
    settled_at      timestamptz,
    settle_attempts int NOT NULL DEFAULT 0,
    settle_error    text,
    wrong_by        uuid REFERENCES users (id) ON DELETE SET NULL,
    wrong_at        timestamptz,
    wrong_reason    text CHECK (char_length(wrong_reason) <= 1000),
    UNIQUE (artifact_id, ordinal)
);

CREATE INDEX review_findings_by_project ON review_findings (org_id, project_id, reviewed_at);
CREATE INDEX review_findings_open ON review_findings (pull_url) WHERE outcome IS NULL;
CREATE INDEX review_findings_by_item ON review_findings (item_id);
