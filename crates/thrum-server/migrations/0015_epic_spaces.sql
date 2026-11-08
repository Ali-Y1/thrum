-- ADR-0020: an epic may have a space, whose reporters and testers see it read only. An epic is
-- still never a part. That a space's epic holds only that space's items and internal ones spans
-- rows, so the board checks it (cairn-lifecycle's membership and space rules), every broken rule
-- at once, as it checks an epic's project (ADR-0019).

ALTER TABLE items DROP CONSTRAINT items_epic_is_internal;
ALTER TABLE items ADD CONSTRAINT items_epic_is_no_part CHECK (kind <> 'epic' OR parent_id IS NULL);
