-- ADR-0062: whether the build's agent resolves a merge conflict that touches no contract file
-- (`.thrum/contract-paths`). Off unless staff turn it on: a person resolves every conflict, as
-- before.
ALTER TABLE projects ADD COLUMN agent_resolves_conflicts boolean NOT NULL DEFAULT false;
