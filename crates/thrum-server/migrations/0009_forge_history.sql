-- The project's repositories as GitHub tells it: pull requests and commits on the default
-- branch, read by the board's sync for insights. Only GitHub logins are kept, never emails.

CREATE TABLE forge_pull_requests (
    project_id  uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    repository  text NOT NULL,          -- owner/name
    number      int NOT NULL,
    url         text NOT NULL,
    title       text NOT NULL,
    author      text,
    state       text NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
    draft       boolean NOT NULL,
    created_at  timestamptz NOT NULL,
    updated_at  timestamptz NOT NULL,
    merged_at   timestamptz,
    closed_at   timestamptz,
    commits     int,
    additions   int,
    deletions   int,
    PRIMARY KEY (project_id, repository, number)
);
CREATE INDEX forge_pull_requests_url ON forge_pull_requests (url);

CREATE TABLE forge_commits (
    project_id   uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    repository   text NOT NULL,
    sha          text NOT NULL,
    committed_at timestamptz NOT NULL,
    author       text,
    header       text NOT NULL,
    -- The Conventional Commit type (feat, fix, …), `merge`, or NULL.
    kind         text,
    -- A Co-Authored-By trailer names Claude.
    ai           boolean NOT NULL DEFAULT false,
    PRIMARY KEY (project_id, repository, sha)
);
CREATE INDEX forge_commits_by_time ON forge_commits (project_id, committed_at);

-- When each repository was last read.
CREATE TABLE forge_syncs (
    project_id uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    repository text NOT NULL,
    synced_at  timestamptz NOT NULL,
    PRIMARY KEY (project_id, repository)
);
