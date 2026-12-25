-- ADR-0024, step 7: what the board names in its own database is thrum's. The wake-ups
-- `cairn_item`, `cairn_jobs` and `cairn_org` become `thrum_item`, `thrum_jobs` and `thrum_org`
-- (beside `thrum_chat`), and the two functions that sent them `thrum_notify_item` and
-- `thrum_notify_job`; their triggers follow the rename.
ALTER FUNCTION cairn_notify_item() RENAME TO thrum_notify_item;
ALTER FUNCTION cairn_notify_job() RENAME TO thrum_notify_job;

CREATE OR REPLACE FUNCTION thrum_notify_item() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('thrum_item', NEW.item_id::text);
    PERFORM pg_notify(
        'thrum_org',
        coalesce((SELECT org_id::text FROM items WHERE id = NEW.item_id), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION thrum_notify_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('thrum_jobs', NEW.org_id::text);
    END IF;
    PERFORM pg_notify('thrum_item', NEW.item_id::text);
    PERFORM pg_notify('thrum_org', NEW.org_id::text);
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION thrum_notify_chat_turn() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('thrum_jobs', NEW.org_id::text);
    END IF;
    PERFORM pg_notify('thrum_chat', NEW.chat_id::text);
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION thrum_notify_board_task() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('thrum_jobs', NEW.org_id::text);
    END IF;
    RETURN NEW;
END $$;

-- An org's dispatch filed before the rename names its token `CAIRN_…`, which the board no
-- longer reads: it names the `THRUM_…` twin now. An org secret of a `CAIRN_…` name cannot be
-- renamed here (its sealed value is bound to its name); staff file it again under `THRUM_…`.
UPDATE orgs
SET dispatch = jsonb_set(dispatch, '{token_env}', to_jsonb('THRUM_' || substr(dispatch ->> 'token_env', 7)))
WHERE dispatch ->> 'token_env' LIKE 'CAIRN\_%';
