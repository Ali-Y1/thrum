-- ADR-0051: connections, an org's MCP servers (a Grafana, a GitHub) saved once and granted to
-- station kinds, the board chat and routines, which name them instead of their own servers.
CREATE TABLE connections (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- The MCP server's name in a run's config: Claude Code names its tools `mcp__<name>__…`.
    name            text NOT NULL CHECK (name ~ '^[a-z0-9][a-z0-9-]{0,31}$' AND name <> 'thrum'),
    -- The connection as staff wrote it (docs/api.md `ConnectionBody`), checked when saved.
    body            jsonb NOT NULL,
    -- What its last check found: the tools it offers (`[{ name, description }]`), or why not.
    tools           jsonb,
    health          text NOT NULL DEFAULT 'unknown' CHECK (health IN ('unknown', 'checking', 'ok', 'failed')),
    health_message  text,
    checked_at      timestamptz,
    -- The runner task a command's check runs as.
    check_task_id   uuid REFERENCES board_tasks (id) ON DELETE SET NULL,
    created_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    updated_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (org_id, name)
);

-- A command's check runs on a runner that may start commands.
ALTER TABLE board_tasks DROP CONSTRAINT board_tasks_kind_check;
ALTER TABLE board_tasks ADD CONSTRAINT board_tasks_kind_check
    CHECK (kind IN ('related_judge', 'routine', 'connection_check'));
-- A task that starts a connection's command goes only to a runner that may (`--mcp-commands`).
ALTER TABLE board_tasks ADD COLUMN needs_commands boolean NOT NULL DEFAULT false;

-- A secret a connection may name as ${NAME}: what ADR-0050 called marked for routines, which now
-- reach outside systems through connections.
ALTER TABLE secrets RENAME COLUMN routines TO connections;

-- How long a run took: from its lease to its end.
ALTER TABLE routine_runs ADD COLUMN started_at timestamptz;
