-- ADR-0063: a runner says whether it can work. A NULL cause: it can, or it never said (a runner
-- from before ADR-0063). The board leases nothing to a runner whose cause is set.
ALTER TABLE runners
    ADD COLUMN health_cause text,
    ADD COLUMN health_detail text,
    ADD COLUMN health_since timestamptz,
    ADD COLUMN health_checked_at timestamptz,
    ADD COLUMN health_next_check_at timestamptz;

-- ADR-0064: an open label decision of the sort that nobody answered in the sort file's
-- `settle_after_hours` is answered by the board with its likeliest option. Such an answer is
-- the board's (`answered_by` NULL), kept apart from staff's.
ALTER TABLE decisions ADD COLUMN settled boolean NOT NULL DEFAULT false;

-- ADR-0065: a pull request's failed CI is rerun once per head commit and workflow; a second
-- failure is kept with the jobs that failed, which the item's wait for a merge shows.
CREATE TABLE ci_reruns (
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    pull_url        text NOT NULL,
    head_sha        text NOT NULL,
    workflow_id     bigint NOT NULL,
    workflow        text NOT NULL,
    run_id          bigint NOT NULL,
    -- The attempt of `run_id` last seen: a webhook delivered twice is one failure.
    attempt         bigint NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    rerun_at        timestamptz,
    failed_again_at timestamptz,
    jobs            text[] NOT NULL DEFAULT '{}',
    PRIMARY KEY (org_id, pull_url, head_sha, workflow_id)
);
