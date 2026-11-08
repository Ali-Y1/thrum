-- ADR-0025: a review that finds a blocking or major problem sends the item back to Build by
-- itself, with the findings as the build's feedback, at most `auto_fix_max_rounds` times before
-- staff take over. Off unless staff turn it on.
ALTER TABLE projects ADD COLUMN auto_fix boolean NOT NULL DEFAULT false;
ALTER TABLE projects ADD COLUMN auto_fix_max_rounds integer NOT NULL DEFAULT 3
    CONSTRAINT projects_auto_fix_max_rounds CHECK (auto_fix_max_rounds BETWEEN 1 AND 10);
