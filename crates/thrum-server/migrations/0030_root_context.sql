-- ADR-0038: what staff keep for every station of an org: a root context for the org and one per
-- project, lean Markdown every job carries. Each save is a new version; a NULL body clears it.
-- A proposer drafts the next version from what happened since (items closed, decisions answered,
-- lessons accepted); staff accept, edit or reject it, and nothing reaches a station unreviewed.
CREATE TABLE context_documents (
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- NULL: the org's own; else that project's.
    project_id  uuid REFERENCES projects (id) ON DELETE CASCADE,
    version     int NOT NULL CHECK (version > 0),
    body        text CHECK (body IS NULL OR btrim(body) <> ''),
    created_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX context_documents_org_version ON context_documents (org_id, version)
    WHERE project_id IS NULL;
CREATE UNIQUE INDEX context_documents_project_version ON context_documents (project_id, version)
    WHERE project_id IS NOT NULL;

CREATE TABLE context_proposals (
    id               uuid PRIMARY KEY,
    org_id           uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- The org context version it was drafted from; once staff save another, it is stale.
    base_version     int NOT NULL CHECK (base_version >= 0),
    body             text NOT NULL CHECK (btrim(body) <> ''),
    -- The proposer's reason for each change.
    reasons          jsonb NOT NULL DEFAULT '[]',
    cost_usd_micros  bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    status           text NOT NULL DEFAULT 'proposed'
                     CHECK (status IN ('proposed', 'accepted', 'rejected', 'stale')),
    created_at       timestamptz NOT NULL DEFAULT now(),
    decided_by       uuid REFERENCES users (id) ON DELETE SET NULL,
    decided_at       timestamptz,
    note             text,
    -- Staff changed the draft before accepting it.
    edited           boolean NOT NULL DEFAULT false,
    -- The org context version accepting it wrote.
    accepted_version int
);
CREATE INDEX context_proposals_by_org ON context_proposals (org_id, created_at DESC);
