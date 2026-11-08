-- ADR-0036: how long the triage conversation waits for a person's next message is the org's
-- setting. NULL: the board host's THRUM_CHAT_IDLE_SECONDS (default 600).
ALTER TABLE orgs ADD COLUMN triage_idle_seconds int
    CHECK (triage_idle_seconds BETWEEN 60 AND 86400);
