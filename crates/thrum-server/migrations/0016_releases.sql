-- ADR-0022: a published release closes what it contains, matched by commits, not by keys in
-- its notes; and a project may ship an item when its verification passes.

-- What the board knows of each pull request an item links once it left review: its merge
-- commit, and the first release that contains it. `merge_sha` NULL: closed without merging.
CREATE TABLE forge_merges (
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    url         text NOT NULL,          -- the pull request
    repository  text NOT NULL,          -- owner/name
    merge_sha   text,
    release_url text,
    release_tag text,
    PRIMARY KEY (org_id, url)
);
CREATE INDEX forge_merges_by_sha ON forge_merges (org_id, repository, merge_sha);

-- The releases the board matched, from the webhook or the history sync, so neither matches
-- one twice.
CREATE TABLE forge_releases (
    org_id       uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    repository   text NOT NULL,
    tag          text NOT NULL,
    url          text NOT NULL,
    published_at timestamptz,
    matched_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, repository, tag)
);

-- A passing verification moves the item from Test to Ship. Off unless staff turn it on.
ALTER TABLE projects ADD COLUMN ship_on_verify boolean NOT NULL DEFAULT false;
