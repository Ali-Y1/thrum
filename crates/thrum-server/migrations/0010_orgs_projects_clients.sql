-- ADR-0012: the board is an organization; projects inside it group repositories; what was
-- called an organization is a client. Renames first, so every existing reference keeps its
-- meaning, then the new projects table.

-- Clients: the companies whose reporters see only their own items.
ALTER TABLE organizations RENAME TO clients;
DO $$
DECLARE c record;
BEGIN
    FOR c IN SELECT table_name FROM information_schema.columns
             WHERE table_schema = current_schema() AND column_name = 'organization_id'
    LOOP
        EXECUTE format('ALTER TABLE %I RENAME COLUMN organization_id TO client_id', c.table_name);
    END LOOP;
END
$$;

-- Organizations: the boards.
ALTER TABLE projects RENAME TO orgs;
DO $$
DECLARE c record;
BEGIN
    FOR c IN SELECT table_name FROM information_schema.columns
             WHERE table_schema = current_schema() AND column_name = 'project_id'
    LOOP
        EXECUTE format('ALTER TABLE %I RENAME COLUMN project_id TO org_id', c.table_name);
    END LOOP;
END
$$;
ALTER INDEX items_by_project RENAME TO items_by_org;

-- An item staff file without a client is internal: reporters and testers never see it.
ALTER TABLE items ALTER COLUMN client_id DROP NOT NULL;

-- Wake-ups: whatever changes an item also notifies its organization's board.
CREATE OR REPLACE FUNCTION cairn_notify_item() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('cairn_item', NEW.item_id::text);
    PERFORM pg_notify(
        'cairn_org',
        coalesce((SELECT org_id::text FROM items WHERE id = NEW.item_id), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION cairn_notify_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status = 'queued' THEN
        PERFORM pg_notify('cairn_jobs', NEW.org_id::text);
    END IF;
    PERFORM pg_notify('cairn_item', NEW.item_id::text);
    PERFORM pg_notify('cairn_org', NEW.org_id::text);
    RETURN NULL;
END
$$;

-- Projects: a product inside an organization, with one or more repositories.
CREATE TABLE projects (
    id         uuid PRIMARY KEY,
    org_id     uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    slug       text NOT NULL CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$' AND length(slug) <= 40),
    name       text NOT NULL CHECK (length(btrim(name)) > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (org_id, slug),
    UNIQUE (id, org_id)
);

-- Every organization starts with one project, `main`, holding what it has.
INSERT INTO projects (id, org_id, slug, name)
SELECT gen_random_uuid(), id, 'main', name FROM orgs;

ALTER TABLE repositories ADD COLUMN project_id uuid;
UPDATE repositories r SET project_id = p.id FROM projects p WHERE p.org_id = r.org_id;
ALTER TABLE repositories ALTER COLUMN project_id SET NOT NULL;
-- A repository's project is in the repository's organization.
ALTER TABLE repositories ADD CONSTRAINT repositories_project
    FOREIGN KEY (project_id, org_id) REFERENCES projects (id, org_id);
CREATE INDEX repositories_by_project ON repositories (project_id);

ALTER TABLE items ADD COLUMN project_id uuid;
UPDATE items i SET project_id = p.id FROM projects p WHERE p.org_id = i.org_id;
ALTER TABLE items ALTER COLUMN project_id SET NOT NULL;
ALTER TABLE items ADD CONSTRAINT items_project
    FOREIGN KEY (project_id, org_id) REFERENCES projects (id, org_id);
CREATE INDEX items_by_project ON items (project_id, created_at DESC);
