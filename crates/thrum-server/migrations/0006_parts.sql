-- ADR-0007: an item splits into parts, each an item of its own with one pull request, and
-- items wait for each other ("blocked by").

ALTER TABLE items ADD COLUMN parent_id uuid REFERENCES items (id) ON DELETE CASCADE;
-- A part's share of its parent's work: {"number": 1, "repository": "api", "tasks": "…"}.
ALTER TABLE items ADD COLUMN part jsonb;
ALTER TABLE items ADD CONSTRAINT items_part_has_parent CHECK ((parent_id IS NULL) = (part IS NULL));
CREATE INDEX items_by_parent ON items (parent_id) WHERE parent_id IS NOT NULL;

-- `item_id` waits until `blocker_id` gets to `until`; only its build waits.
CREATE TABLE item_blockers (
    item_id    uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    blocker_id uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    until      text NOT NULL CHECK (until IN ('merged', 'verified', 'released')),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (item_id, blocker_id),
    CHECK (item_id <> blocker_id)
);
CREATE INDEX item_blockers_by_blocker ON item_blockers (blocker_id);

-- A pull request event finds the items that link it (a build's branch carries no key the
-- forge's case-exact scan reads).
CREATE INDEX item_links_by_url ON item_links (url);
