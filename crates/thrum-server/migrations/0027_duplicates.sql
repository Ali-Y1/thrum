-- ADR-0033: a duplicate is a triage outcome the board acts on. Every report is an item; a
-- triage (or staff) rules one a duplicate of another, its original, and the board closes it as
-- won't do with this link. One original per item, one hop (the duplicates of an item that
-- becomes a duplicate follow it to its original); never an epic or a part on either end (a
-- CHECK holds the duplicate's side, the board the original's). Who also reported the original
-- is read from its duplicates, not stored twice.
ALTER TABLE items ADD COLUMN duplicate_of_id uuid REFERENCES items (id) ON DELETE SET NULL;
ALTER TABLE items ADD CONSTRAINT items_duplicate_is_an_item
    CHECK (duplicate_of_id IS NULL OR (kind <> 'epic' AND parent_id IS NULL AND duplicate_of_id <> id));
CREATE INDEX items_by_duplicate_of ON items (duplicate_of_id) WHERE duplicate_of_id IS NOT NULL;

