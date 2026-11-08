-- ADR-0024, step 2: the board names a new item's branch thrum/<key>. An item filed before keeps
-- the cairn/<key> its builds and pull requests already use, so its branch is stored, as a
-- part's is (0011); a branch stays NULL only on an item filed from now on, and is derived.

ALTER TABLE items DROP CONSTRAINT items_branch_of_part;
UPDATE items SET branch = 'cairn/' || lower(key) WHERE branch IS NULL;
ALTER TABLE items ADD CONSTRAINT items_branch_not_blank
    CHECK (branch IS NULL OR length(btrim(branch)) > 0);
