-- ADR-0015: a part is a row of its item, keyed by the item's key and its number (SB-11.1),
-- never by the org's counter; parts stack on each other's branches; each station sets the
-- next one's thinking.

-- The branch a part's build commits to. Parts filed before keep the one they were built on
-- (`cairn/sb-14`); an item's own is `cairn/<key>` and is not stored.
ALTER TABLE items ADD COLUMN branch text;
UPDATE items SET branch = 'cairn/' || lower(key) WHERE parent_id IS NOT NULL;
ALTER TABLE items ADD CONSTRAINT items_branch_of_part
    CHECK (branch IS NULL OR (parent_id IS NOT NULL AND length(btrim(branch)) > 0));

-- A part shares its parent's number; numbers stay unique among items.
ALTER TABLE items DROP CONSTRAINT items_project_id_number_key;
UPDATE items p SET key = parent.key || '.' || (p.part ->> 'number'), number = parent.number
FROM items parent
WHERE parent.id = p.parent_id;
CREATE UNIQUE INDEX items_number ON items (org_id, number) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX items_part_number ON items (parent_id, ((part ->> 'number')::int))
    WHERE parent_id IS NOT NULL;

-- The part it stacks on got new commits since this part's last passing build.
ALTER TABLE items ADD COLUMN behind boolean NOT NULL DEFAULT false;

-- What each station runs with on this item, by station:
-- {"build": {"ask": {"model": "sonnet", "effort": "low"}, "artifact": "<uuid>", "staff": {...}}}.
ALTER TABLE items ADD COLUMN thinking jsonb NOT NULL DEFAULT '{}';

-- A part may build on a sibling's branch (`stack`). Existing links keep what they wait for.
ALTER TABLE item_blockers DROP CONSTRAINT item_blockers_until_check;
ALTER TABLE item_blockers ADD CONSTRAINT item_blockers_until_check
    CHECK (until IN ('stack', 'merged', 'verified', 'released'));

-- The head commit the sync last saw: a newer one is a push, as GitHub's `synchronize`.
ALTER TABLE forge_pull_requests ADD COLUMN head_sha text;
