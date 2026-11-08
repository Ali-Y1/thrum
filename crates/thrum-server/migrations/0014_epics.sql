-- ADR-0019: an epic is an item of kind `epic` that groups a project's items under one goal.
-- It runs no stations and stands in no column: its `state` is NULL. It is open until every
-- member is closed, then done (both derived, never stored); staff may close it by hand as
-- won't do, the one state it stores, in `outcome`. The seven-column CHECKs (items_state,
-- items_outcome_when_closed) hold as before for every other item, which keeps a column.

ALTER TABLE items DROP CONSTRAINT items_kind_check;
ALTER TABLE items ADD CONSTRAINT items_kind_check
    CHECK (kind IN ('bug', 'feature', 'task', 'epic'));

ALTER TABLE items ALTER COLUMN state DROP NOT NULL;
ALTER TABLE items ADD CONSTRAINT items_epic_in_no_column CHECK ((kind = 'epic') = (state IS NULL));
ALTER TABLE items ADD CONSTRAINT items_epic_closes_as_wont_do
    CHECK (kind <> 'epic' OR outcome IS NULL OR outcome = 'wont_do');
-- Epics are staff's: internal (no space), and never a part.
ALTER TABLE items ADD CONSTRAINT items_epic_is_internal
    CHECK (kind <> 'epic' OR (space_id IS NULL AND parent_id IS NULL));

-- Membership is its own link, not `parent_id` (which means "part of" and carries the merge
-- rules): an item belongs to at most one epic, of its own org and project; an epic belongs to
-- none, and a part joins through its item. That the target is an epic of the same project is
-- checked by the board (cairn-lifecycle's membership rules), with every broken rule at once.
ALTER TABLE items ADD COLUMN epic_id uuid REFERENCES items (id) ON DELETE SET NULL;
ALTER TABLE items ADD CONSTRAINT items_epic_member
    CHECK (epic_id IS NULL OR (kind <> 'epic' AND parent_id IS NULL AND epic_id <> id));
CREATE INDEX items_by_epic ON items (epic_id) WHERE epic_id IS NOT NULL;
CREATE INDEX items_epics ON items (org_id, project_id) WHERE kind = 'epic';
