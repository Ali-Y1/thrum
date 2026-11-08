-- ADR-0004: every item has one conversation; what a person approved is kept; the database
-- wakes the app and the runners when something changes.

CREATE TABLE messages (
    id             bigserial PRIMARY KEY,
    item_id        uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    author_kind    text NOT NULL CHECK (author_kind IN ('reporter', 'tester', 'staff', 'agent')),
    author_user_id uuid REFERENCES users (id),
    -- The station run that wrote it, for the agent's messages.
    job_id         uuid REFERENCES jobs (id) ON DELETE SET NULL,
    body           text NOT NULL CHECK (btrim(body) <> ''),
    created_at     timestamptz NOT NULL DEFAULT now(),
    CHECK ((author_kind = 'agent') = (author_user_id IS NULL))
);
CREATE INDEX messages_by_item ON messages (item_id, id);

-- Comments were timeline events; they are the conversation now.
WITH moved AS (
    DELETE FROM events
    WHERE kind = 'comment'
      AND actor_kind IN ('reporter', 'tester', 'staff', 'agent')
      AND (actor_kind = 'agent') = (actor_user_id IS NULL)
      AND btrim(coalesce(data ->> 'body', '')) <> ''
    RETURNING id, item_id, actor_kind, actor_user_id, data ->> 'body' AS body, created_at
)
INSERT INTO messages (item_id, author_kind, author_user_id, body, created_at)
SELECT item_id, actor_kind, actor_user_id, body, created_at FROM moved ORDER BY id;

-- Jobs stored before: their scope `write_comment` is `write_message` now (job/v1, ADR-0004).
UPDATE jobs SET payload = jsonb_set(
    payload, '{scopes}',
    (SELECT jsonb_agg(CASE WHEN s = '"write_comment"'::jsonb THEN '"write_message"'::jsonb ELSE s END)
     FROM jsonb_array_elements(payload -> 'scopes') AS s)
)
WHERE payload -> 'scopes' ? 'write_comment';

-- A move now cancels the open runs preparing the state it leaves; do the same for runs left
-- open by moves made before.
UPDATE jobs SET status = 'cancelled', token_hash = NULL, finished_at = now()
WHERE status IN ('queued', 'leased') AND mode = 'advisory'
  AND station IN ('triage', 'plan', 'spec', 'build')
  AND to_state <> (SELECT state FROM items WHERE items.id = jobs.item_id);

-- The artifacts staff approved on the way, by station: {"plan": "<artifact id>", …}.
ALTER TABLE items ADD COLUMN approved jsonb NOT NULL DEFAULT '{}';

-- Wake-ups. `cairn_item` carries an item id: its timeline, conversation or jobs changed.
-- `cairn_jobs` carries a project id: a job is waiting for a runner.
CREATE FUNCTION cairn_notify_item() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('cairn_item', NEW.item_id::text);
    RETURN NULL;
END
$$;

CREATE TRIGGER events_notify AFTER INSERT ON events
    FOR EACH ROW EXECUTE FUNCTION cairn_notify_item();
CREATE TRIGGER messages_notify AFTER INSERT ON messages
    FOR EACH ROW EXECUTE FUNCTION cairn_notify_item();

CREATE FUNCTION cairn_notify_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('cairn_jobs', NEW.project_id::text);
    END IF;
    PERFORM pg_notify('cairn_item', NEW.item_id::text);
    RETURN NULL;
END
$$;

CREATE TRIGGER jobs_notify AFTER INSERT OR UPDATE OF status ON jobs
    FOR EACH ROW EXECUTE FUNCTION cairn_notify_job();
