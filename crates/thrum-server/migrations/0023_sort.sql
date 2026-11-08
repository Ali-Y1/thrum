-- ADR-0031: the board sorts an item with Jev. Each org's sort file is versioned like a station
-- definition; an org without one is never sorted. A NULL body removes the file.
CREATE TABLE sort_definitions (
    org_id     uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    version    int NOT NULL CHECK (version > 0),
    body       jsonb CHECK (body IS NULL OR jsonb_typeof(body) = 'object'),
    created_by uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, version)
);

-- A plan, spec, build or review job waits for the item's sort until this instant, so the run
-- gets the model and effort the sort chose; no runner leases it before. A sort that fails or
-- is late never holds it longer. `sort_claimed_at`: the board took it to sort.
ALTER TABLE jobs ADD COLUMN sort_hold_until timestamptz;
ALTER TABLE jobs ADD COLUMN sort_claimed_at timestamptz;
CREATE INDEX jobs_sort_held ON jobs (sort_hold_until) WHERE sort_hold_until IS NOT NULL;
