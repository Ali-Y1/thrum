-- ADR-0043: work the board hands to a runner that belongs to no item (the first kind: judging
-- a related-items tuning's candidates, ADR-0042), leased like a chat turn (ADR-0035) to a
-- runner that says it takes tasks, with a token that may only report on its own task.
CREATE TABLE board_tasks (
    id                  uuid PRIMARY KEY,
    org_id              uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    kind                text NOT NULL CHECK (kind IN ('related_judge')),
    status              text NOT NULL DEFAULT 'queued'
                        CHECK (status IN ('queued', 'leased', 'done', 'failed', 'expired')),
    -- What the runner works on, as it is handed out.
    payload             jsonb NOT NULL,
    model               text NOT NULL,
    effort              text NOT NULL,
    max_usd_micros      bigint NOT NULL CHECK (max_usd_micros >= 0),
    runner_labels       text[] NOT NULL DEFAULT '{}',
    -- How long it may wait for a runner before it expires.
    queue_seconds       int NOT NULL CHECK (queue_seconds > 0),
    runner_id           uuid REFERENCES runners (id) ON DELETE SET NULL,
    token_hash          text UNIQUE,
    lease_expires_at    timestamptz,
    attempts            int NOT NULL DEFAULT 0,
    cost_usd_micros     bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    cause               text,
    created_at          timestamptz NOT NULL DEFAULT clock_timestamp(),
    leased_at           timestamptz,
    finished_at         timestamptz
);
CREATE INDEX board_tasks_queued ON board_tasks (org_id, created_at) WHERE status = 'queued';
CREATE INDEX board_tasks_leased ON board_tasks (lease_expires_at) WHERE status = 'leased';

-- A queued task wakes the runners waiting on a lease, as a job does.
CREATE FUNCTION thrum_notify_board_task() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('cairn_jobs', NEW.org_id::text);
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER board_tasks_notify AFTER INSERT OR UPDATE OF status ON board_tasks
    FOR EACH ROW EXECUTE FUNCTION thrum_notify_board_task();

-- A tuning's judge is a task now, not a call from the board. Who started the run (none: the
-- board) names its org event when it ends, and `scoring_at` holds a run being scored once.
ALTER TABLE related_tunings
    ADD COLUMN task_id uuid REFERENCES board_tasks (id) ON DELETE SET NULL,
    ADD COLUMN started_by uuid REFERENCES users (id) ON DELETE SET NULL,
    ADD COLUMN scoring_at timestamptz;
