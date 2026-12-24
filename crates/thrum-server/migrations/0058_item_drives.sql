-- ADR-0085: an item driven from a person's own session. While a drive holds (`until` is still
-- ahead), no runner and no GitHub Actions run takes the item's jobs, nor its parts': the person
-- claims each one as it queues. The drive is a lease the person's work on the item renews; once
-- it lapses the board removes it, says so on the timeline, and the runners take the item's jobs
-- from where they stand. One row per item, the item a part is of (parts follow it).
CREATE TABLE item_drives (
    item_id uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    since   timestamptz NOT NULL DEFAULT now(),
    until   timestamptz NOT NULL,
    CHECK (until > since)
);

CREATE INDEX item_drives_until ON item_drives (until);

-- A decision answered in the session that asked it (ADR-0085): the person answered it there,
-- before the artifact reached the board. It is recorded answered, never open.
ALTER TABLE decisions ADD COLUMN in_session boolean NOT NULL DEFAULT false;
