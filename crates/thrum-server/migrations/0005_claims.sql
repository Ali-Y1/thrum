-- A person may take a station's job into their own Claude Code session (the cairn plugin):
-- the job is leased to them instead of a runner.
ALTER TABLE jobs ADD COLUMN claimed_by uuid REFERENCES users (id) ON DELETE SET NULL;
