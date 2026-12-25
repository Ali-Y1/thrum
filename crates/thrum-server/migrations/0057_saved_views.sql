-- ADR-0083: saved views. A view is a name and the board's filters (the address of the board:
-- space, project, epic, labels, priority, kind, the search, the sort, needs-you, closed, board
-- or list), shown as tabs above the board. A person's own view has an owner; a shared view has
-- none and is listed to the org's staff. A view preference, not item data: no timeline entry,
-- no event, nothing a job or insights read.
CREATE TABLE saved_views (
    id         uuid PRIMARY KEY,
    org_id     uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- NULL: shared with the org's staff.
    owner_id   uuid REFERENCES users (id) ON DELETE CASCADE,
    name       text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 60),
    filter     jsonb NOT NULL CHECK (jsonb_typeof(filter) = 'object'),
    position   integer NOT NULL,
    created_by uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- One name per tab strip: a person's own names, and the org's shared names.
CREATE UNIQUE INDEX saved_views_own_name ON saved_views (org_id, owner_id, lower(btrim(name)))
    WHERE owner_id IS NOT NULL;
CREATE UNIQUE INDEX saved_views_shared_name ON saved_views (org_id, lower(btrim(name)))
    WHERE owner_id IS NULL;
CREATE INDEX saved_views_by_owner ON saved_views (owner_id);
