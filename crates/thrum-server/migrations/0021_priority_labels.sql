-- ADR-0027: an item's priority orders the board's columns and the runners' queue; staff set
-- it and an item's labels by hand. A part has no priority of its own: it runs at its
-- parent's, so its column keeps the default and is never read.
ALTER TABLE items ADD COLUMN priority text NOT NULL DEFAULT 'normal'
    CONSTRAINT items_priority CHECK (priority IN ('urgent', 'high', 'normal', 'low'));

-- The sort key: urgent first. One definition for the board and the lease.
CREATE FUNCTION priority_rank(p text) RETURNS integer
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$ SELECT CASE p WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END $$;

CREATE INDEX items_by_label ON items USING gin (labels);
