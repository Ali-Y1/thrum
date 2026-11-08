-- ADR-0050: routines, an org's scheduled agent runs on a runner that reach outside systems
-- through the MCP servers they name and propose what they find as items staff confirm.
CREATE TABLE routines (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- Where its findings are filed by default, and whose secrets shadow the org's.
    project_id  uuid NOT NULL,
    name        text NOT NULL CHECK (name ~ '^[a-z0-9][a-z0-9-]{0,47}$'),
    -- The routine as staff wrote it (docs/api.md `RoutineBody`), checked when it is saved.
    body        jsonb NOT NULL,
    -- When the background tick queues its next run; none while its body says it is disabled.
    next_run_at timestamptz,
    created_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    updated_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (org_id, name),
    FOREIGN KEY (project_id, org_id) REFERENCES projects (id, org_id) ON DELETE CASCADE
);
CREATE INDEX routines_due ON routines (next_run_at) WHERE next_run_at IS NOT NULL;

ALTER TABLE board_tasks DROP CONSTRAINT board_tasks_kind_check;
ALTER TABLE board_tasks ADD CONSTRAINT board_tasks_kind_check
    CHECK (kind IN ('related_judge', 'routine'));

-- One run of a routine: queued as a board task, or skipped with the cause.
CREATE TABLE routine_runs (
    id              uuid PRIMARY KEY,
    routine_id      uuid NOT NULL REFERENCES routines (id) ON DELETE CASCADE,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    task_id         uuid REFERENCES board_tasks (id) ON DELETE SET NULL,
    trigger         text NOT NULL CHECK (trigger IN ('schedule', 'manual')),
    started_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    status          text NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued', 'running', 'done', 'failed', 'expired', 'skipped')),
    summary         text,
    report          text,
    cost_usd_micros bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    cause           text,
    created_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    reported_at     timestamptz,
    finished_at     timestamptz
);
CREATE INDEX routine_runs_by_routine ON routine_runs (routine_id, created_at DESC);
CREATE INDEX routine_runs_by_org ON routine_runs (org_id, created_at);
CREATE UNIQUE INDEX routine_runs_by_task ON routine_runs (task_id) WHERE task_id IS NOT NULL;

-- What a run found: a proposal until staff file it, add it to an item or dismiss it; a repeat
-- of an earlier finding when the run saw the same problem again.
CREATE TABLE routine_findings (
    id          uuid PRIMARY KEY,
    run_id      uuid NOT NULL REFERENCES routine_runs (id) ON DELETE CASCADE,
    routine_id  uuid NOT NULL REFERENCES routines (id) ON DELETE CASCADE,
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    title       text NOT NULL,
    body        text NOT NULL,
    severity    text NOT NULL CHECK (severity IN ('info', 'low', 'medium', 'high', 'critical')),
    status      text NOT NULL
                CHECK (status IN ('proposed', 'filed', 'attached', 'dismissed', 'repeat')),
    repeat_of   uuid REFERENCES routine_findings (id) ON DELETE SET NULL,
    -- How often a first finding was seen again, and when last.
    seen        int NOT NULL DEFAULT 1,
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    item_id     uuid REFERENCES items (id) ON DELETE SET NULL,
    -- The org's items most like it, searched once when staff first read it:
    -- [{ key, title, state, outcome, similarity }]; none until then.
    matches     jsonb,
    decided_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    decided_at  timestamptz,
    created_at  timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX routine_findings_by_run ON routine_findings (run_id, created_at);
CREATE INDEX routine_findings_by_routine ON routine_findings (routine_id, created_at DESC);
CREATE INDEX routine_findings_proposed ON routine_findings (org_id, created_at)
    WHERE status = 'proposed';

-- A secret a routine may name (ADR-0050), beside the station kinds and sessions.
ALTER TABLE secrets ADD COLUMN routines boolean NOT NULL DEFAULT false;
