-- ADR-0029: a problem found once an item shipped is a new bug that follows it up. A shipped
-- item is never reopened: the follow-up points at it, its origin, one origin per item. A
-- follow-up is an item, never a part or an epic, and its origin is another item of its org,
-- in Ship or closed as done when it was filed: the board checks that (thrum-lifecycle's
-- follow-up rules), with every broken rule at once.
ALTER TABLE items ADD COLUMN follows_up_id uuid REFERENCES items (id) ON DELETE SET NULL;
ALTER TABLE items ADD CONSTRAINT items_follow_up_is_an_item
    CHECK (follows_up_id IS NULL OR (kind <> 'epic' AND parent_id IS NULL AND follows_up_id <> id));
CREATE INDEX items_by_follows_up ON items (follows_up_id) WHERE follows_up_id IS NOT NULL;
