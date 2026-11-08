-- ADR-0035: the board chat. A person's own assistant in an org: each message queues a turn a
-- runner takes with a chat token that reads as the chat's owner and may only propose writes,
-- which the owner confirms. Each org's chat file is versioned like the sort file; an org
-- without one has no chat. A NULL body removes the file.
CREATE TABLE chat_definitions (
    org_id     uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    version    int NOT NULL CHECK (version > 0),
    body       jsonb CHECK (body IS NULL OR jsonb_typeof(body) = 'object'),
    created_by uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, version)
);

-- A chat belongs to one person in one org; nobody else reads it. `runner_id` and `session_id`
-- are the Claude Code session the last runner kept for it, resumed by the same runner within
-- the file's `idle_seconds` of `session_at`. `title` is NULL until the assistant names the chat
-- on its first answer or its owner renames it.
CREATE TABLE chats (
    id         uuid PRIMARY KEY,
    org_id     uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    title      text CHECK (title IS NULL OR btrim(title) <> ''),
    runner_id  uuid REFERENCES runners (id) ON DELETE SET NULL,
    session_id text,
    session_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX chats_by_owner ON chats (org_id, user_id, updated_at DESC);

-- The person's lines, the assistant's (with what it ran on and cost) and the board's own notes
-- (a refusal, a confirmed proposal's result, a turn that expired).
CREATE TABLE chat_messages (
    id              bigserial PRIMARY KEY,
    chat_id         uuid NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    author          text NOT NULL CHECK (author IN ('person', 'assistant', 'board')),
    body            text NOT NULL CHECK (btrim(body) <> ''),
    model           text,
    effort          text,
    cost_usd_micros bigint CHECK (cost_usd_micros IS NULL OR cost_usd_micros >= 0),
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX chat_messages_by_chat ON chat_messages (chat_id, id);

-- One turn per person message. Jev picks `model` and `effort` outside the message's
-- transaction; until it answers (at most `jev_until`) no runner leases the turn, after that it
-- runs on the file's default. A turn waits `queue_seconds` from `queued_at` for a runner; a
-- lost lease is retried once (`attempts` counts leases). `user_id` is the chat's owner, whose
-- daily spend the turn counts in.
CREATE TABLE chat_turns (
    id                  uuid PRIMARY KEY,
    chat_id             uuid NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    org_id              uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    user_id             uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    message_id          bigint NOT NULL REFERENCES chat_messages (id) ON DELETE CASCADE,
    status              text NOT NULL DEFAULT 'queued'
                        CHECK (status IN ('queued', 'leased', 'done', 'expired', 'refused')),
    model               text,
    effort              text,
    jev_until           timestamptz,
    max_usd_micros      bigint NOT NULL CHECK (max_usd_micros >= 0),
    max_steps           int NOT NULL CHECK (max_steps > 0),
    runner_labels       text[] NOT NULL DEFAULT '{}',
    queue_seconds       int NOT NULL CHECK (queue_seconds > 0),
    queued_at           timestamptz NOT NULL DEFAULT clock_timestamp(),
    runner_id           uuid REFERENCES runners (id) ON DELETE SET NULL,
    token_hash          text UNIQUE,
    lease_expires_at    timestamptz,
    attempts            int NOT NULL DEFAULT 0,
    jev_cost_usd_micros bigint NOT NULL DEFAULT 0 CHECK (jev_cost_usd_micros >= 0),
    cost_usd_micros     bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    -- The assistant's line that ended it, and whether the run failed.
    reply_id            bigint REFERENCES chat_messages (id) ON DELETE SET NULL,
    error               boolean NOT NULL DEFAULT false,
    created_at          timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_at         timestamptz
);
CREATE UNIQUE INDEX chat_turns_one_open ON chat_turns (chat_id) WHERE status IN ('queued', 'leased');
CREATE INDEX chat_turns_queued ON chat_turns (org_id, created_at) WHERE status = 'queued';
CREATE INDEX chat_turns_leased ON chat_turns (lease_expires_at) WHERE status = 'leased';
CREATE INDEX chat_turns_spend ON chat_turns (org_id, user_id, created_at);

-- A write the assistant proposed in a turn, shown under the turn's reply (`message_id`, set
-- when it replies) for the owner to confirm or reject before `expires_at`. `item_title` and
-- `before` are the item's title and, for move, priority and labels, its value as the owner saw
-- them when it was proposed, so the card reads "normal -> high".
CREATE TABLE chat_proposals (
    id          uuid PRIMARY KEY,
    chat_id     uuid NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    turn_id     uuid NOT NULL REFERENCES chat_turns (id) ON DELETE CASCADE,
    message_id  bigint REFERENCES chat_messages (id) ON DELETE CASCADE,
    action      jsonb NOT NULL CHECK (jsonb_typeof(action) = 'object'),
    status      text NOT NULL DEFAULT 'proposed'
                CHECK (status IN ('proposed', 'confirmed', 'rejected', 'failed', 'expired')),
    result      text,
    item_key    text,
    item_title  text,
    before      jsonb CHECK (before IS NULL OR jsonb_typeof(before) = 'object'),
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    decided_at  timestamptz
);
CREATE INDEX chat_proposals_by_message ON chat_proposals (message_id);
CREATE INDEX chat_proposals_open ON chat_proposals (expires_at) WHERE status = 'proposed';

-- A runner that asked for chat turns, and when: the chat is `offline` without one.
ALTER TABLE runners ADD COLUMN chat_seen_at timestamptz;

-- Wake-ups. `thrum_chat` carries a chat id: its messages, turn or proposals changed. A turn
-- that is queued, or gets its model while queued, also wakes the org's leases (`cairn_jobs`).
CREATE FUNCTION thrum_notify_chat() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('thrum_chat', NEW.chat_id::text);
    RETURN NULL;
END
$$;

CREATE TRIGGER chat_messages_notify AFTER INSERT ON chat_messages
    FOR EACH ROW EXECUTE FUNCTION thrum_notify_chat();
-- A proposal shows once its turn replied, so it wakes nobody before that.
CREATE TRIGGER chat_proposals_notify AFTER INSERT OR UPDATE OF status, message_id ON chat_proposals
    FOR EACH ROW WHEN (NEW.message_id IS NOT NULL) EXECUTE FUNCTION thrum_notify_chat();

CREATE FUNCTION thrum_notify_chat_turn() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('cairn_jobs', NEW.org_id::text);
    END IF;
    PERFORM pg_notify('thrum_chat', NEW.chat_id::text);
    RETURN NULL;
END
$$;

CREATE TRIGGER chat_turns_notify AFTER INSERT OR UPDATE OF status, model ON chat_turns
    FOR EACH ROW EXECUTE FUNCTION thrum_notify_chat_turn();
