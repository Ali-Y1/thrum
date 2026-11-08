-- The board refreshes itself (ADR-0005 follow-up): whatever changes an item also notifies its
-- project, so one long-poll per board learns that a card moved, started or stopped working.
CREATE OR REPLACE FUNCTION cairn_notify_item() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('cairn_item', NEW.item_id::text);
    PERFORM pg_notify(
        'cairn_project',
        coalesce((SELECT project_id::text FROM items WHERE id = NEW.item_id), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION cairn_notify_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('cairn_jobs', NEW.project_id::text);
    END IF;
    PERFORM pg_notify('cairn_item', NEW.item_id::text);
    PERFORM pg_notify('cairn_project', NEW.project_id::text);
    RETURN NULL;
END
$$;
