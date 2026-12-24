-- ADR-0077: the board merges the pull requests that need no person. Off unless staff turn it
-- on: every pull request waits for a person's merge, as before.
ALTER TABLE projects ADD COLUMN merge_after_review boolean NOT NULL DEFAULT false;

-- What the board found when it went to merge one pull request of an item at one head commit:
-- `waiting` (GitHub does not let it yet: required checks pending, a failing check; looked at
-- again), `merging` (a merge is under way: no second one starts), `merged`, or `refused` (a
-- refusal the board does not retry on this head: a conflict, missing permission, a race). The
-- reason is what staff read on the item's merge wait.
CREATE TABLE board_merges (
    item_id    uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    url        text NOT NULL,
    head_sha   text NOT NULL,
    state      text NOT NULL CHECK (state IN ('waiting', 'merging', 'merged', 'refused')),
    reason     text NOT NULL DEFAULT '',
    -- The review whose pass the attempt stood on: a new review is looked at again at once.
    review_id  uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (item_id, url, head_sha)
);
