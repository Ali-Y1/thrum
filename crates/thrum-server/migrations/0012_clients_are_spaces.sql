-- ADR-0016: what ADR-0012 called a client is a space. Only the names change: the table, its
-- columns, and the constraints and indexes that still carried the older name
-- `organizations` (0001) under the table 0010 renamed. No row changes.

ALTER TABLE clients RENAME TO spaces;
ALTER TABLE memberships RENAME COLUMN client_id TO space_id;
ALTER TABLE items RENAME COLUMN client_id TO space_id;

-- A constraint's index is renamed with it.
ALTER TABLE spaces RENAME CONSTRAINT organizations_pkey TO spaces_pkey;
ALTER TABLE spaces RENAME CONSTRAINT organizations_project_id_fkey TO spaces_org_id_fkey;
ALTER TABLE spaces RENAME CONSTRAINT organizations_project_id_name_key TO spaces_org_id_name_key;
ALTER TABLE spaces RENAME CONSTRAINT organizations_project_id_external_id_key
    TO spaces_org_id_external_id_key;
ALTER TABLE memberships RENAME CONSTRAINT memberships_organization_id_fkey
    TO memberships_space_id_fkey;
ALTER TABLE items RENAME CONSTRAINT items_organization_id_fkey TO items_space_id_fkey;
