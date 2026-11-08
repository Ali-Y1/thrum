-- ADR-0008: seven columns (plan, spec, build, review, test, ship, close), each running its
-- stations in order. Moves no longer wait for gates, a closed item records how it ended, and
-- jobs and artifacts name the column and step they ran at (job/v2, artifact/v2).

CREATE FUNCTION pg_temp.column_of_state(old text) RETURNS text LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE old
        WHEN 'submitted' THEN 'plan' WHEN 'needs_info' THEN 'plan' WHEN 'validated' THEN 'plan'
        WHEN 'accepted' THEN 'spec'
        WHEN 'specified' THEN 'build' WHEN 'in_progress' THEN 'build' WHEN 'failed' THEN 'build'
        WHEN 'in_review' THEN 'review'
        WHEN 'on_stage' THEN 'test'
        WHEN 'verified' THEN 'ship'
        WHEN 'released' THEN 'close' WHEN 'closed' THEN 'close'
        ELSE old END
$$;

-- Where each station kind runs now, and its place there.
CREATE FUNCTION pg_temp.column_of_station(station text) RETURNS text LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE station
        WHEN 'triage' THEN 'plan' WHEN 'plan' THEN 'plan' WHEN 'spec' THEN 'spec'
        WHEN 'build' THEN 'build' WHEN 'check' THEN 'review' WHEN 'review' THEN 'review'
        WHEN 'verify' THEN 'test' WHEN 'release' THEN 'ship' ELSE 'close' END
$$;

CREATE FUNCTION pg_temp.step_of_station(station text) RETURNS int LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE station WHEN 'plan' THEN 1 WHEN 'review' THEN 1 ELSE 0 END
$$;

-- Items: the new columns, and how a closed one ended.
ALTER TABLE items ADD COLUMN outcome text CHECK (outcome IN ('done', 'wont_do'));
UPDATE items SET outcome = CASE state WHEN 'released' THEN 'done' ELSE 'wont_do' END
WHERE state IN ('released', 'closed');
UPDATE items SET state = pg_temp.column_of_state(state);
ALTER TABLE items ADD CONSTRAINT items_state
    CHECK (state IN ('plan', 'spec', 'build', 'review', 'test', 'ship', 'close'));
ALTER TABLE items ADD CONSTRAINT items_outcome_when_closed
    CHECK ((state = 'close') = (outcome IS NOT NULL));

-- No gates: a move commits at once, and the check is the first station in review.
DROP TABLE pending_moves;

-- Jobs run in a column, at a step. The open ones are job/v1 documents, which no runner
-- reads any more: they are cancelled, and staff run the station again.
UPDATE jobs SET status = 'cancelled', token_hash = NULL, finished_at = now()
WHERE status IN ('queued', 'leased');
ALTER TABLE jobs RENAME COLUMN to_state TO column_state;
UPDATE jobs SET column_state = pg_temp.column_of_station(station),
                step_index = pg_temp.step_of_station(station);
ALTER TABLE jobs DROP COLUMN from_state;
ALTER TABLE jobs DROP COLUMN mode;

-- Artifacts become artifact/v2: the column and step their station runs at, no transition.
UPDATE artifacts SET payload = (payload - 'transition') || jsonb_build_object(
    'schema', 'artifact/v2',
    'column', pg_temp.column_of_station(station),
    'step', pg_temp.step_of_station(station));

-- Every project gets the standard workflow/v2, keeping the model and effort staff chose for
-- each station kind.
CREATE TEMP TABLE old_thinking ON COMMIT DROP AS
SELECT p.id AS project_id, s.step ->> 'station' AS station,
       jsonb_strip_nulls(jsonb_build_object('model', s.step -> 'model', 'effort', s.step -> 'effort'))
           AS thinking
FROM projects p,
LATERAL (
    SELECT jsonb_array_elements(coalesce(p.workflow -> 'intake' -> 'stations', '[]')) AS step
    UNION ALL
    SELECT jsonb_array_elements(coalesce(t -> 'stations', '[]'))
    FROM jsonb_array_elements(coalesce(p.workflow -> 'transitions', '[]')) AS t
) AS s;

UPDATE projects SET workflow = '{"schema":"workflow/v2","intake":{"filed_by":["reporter","tester","staff"]},"stations":{"plan":[{"station":"triage","budget":{"tokens":4000000,"seconds":3600,"usd_micros":4000000}},{"station":"plan","budget":{"tokens":4000000,"seconds":1200,"usd_micros":3000000}}],"spec":[{"station":"spec","budget":{"tokens":5000000,"seconds":1200,"usd_micros":4000000}}],"build":[{"station":"build","runner_labels":["build","push"],"budget":{"tokens":30000000,"seconds":3600,"usd_micros":20000000}}],"review":[{"station":"check","runner_labels":["build"],"budget":{"tokens":5000000,"seconds":1800,"usd_micros":4000000}},{"station":"review","budget":{"tokens":5000000,"seconds":1200,"usd_micros":4000000}}],"test":[{"station":"verify","runner_labels":["stage-access"],"budget":{"tokens":4000000,"seconds":1800,"usd_micros":3000000}}],"ship":[{"station":"release","budget":{"tokens":1000000,"seconds":300,"usd_micros":500000}}],"close":[{"station":"close","budget":{"tokens":1000000,"seconds":300,"usd_micros":500000}}]},"moves":[{"from":"plan","to":"spec","moved_by":["staff"],"requires":["plan"]},{"from":"spec","to":"build","moved_by":["staff"],"requires":["spec"]},{"from":"spec","to":"plan","moved_by":["staff"],"reason":true},{"from":"build","to":"spec","moved_by":["staff"],"reason":true},{"from":"build","to":"review","moved_by":["staff","forge"]},{"from":"review","to":"build","moved_by":["staff","forge"]},{"from":"review","to":"test","moved_by":["staff","forge"]},{"from":"test","to":"ship","moved_by":["tester","staff"]},{"from":"test","to":"build","moved_by":["tester","staff"],"reason":true},{"from":"ship","to":"close","moved_by":["staff","forge"]},{"from":"plan","to":"close","moved_by":["staff"],"reason":true},{"from":"spec","to":"close","moved_by":["staff"],"reason":true},{"from":"build","to":"close","moved_by":["staff"],"reason":true},{"from":"review","to":"close","moved_by":["staff"],"reason":true},{"from":"test","to":"close","moved_by":["staff"],"reason":true}]}'::jsonb;

DO $$
DECLARE
    spot record;
BEGIN
    FOR spot IN SELECT * FROM (VALUES
        ('plan', 0, 'triage'), ('plan', 1, 'plan'), ('spec', 0, 'spec'), ('build', 0, 'build'),
        ('review', 0, 'check'), ('review', 1, 'review'), ('test', 0, 'verify'),
        ('ship', 0, 'release'), ('close', 0, 'close')) AS v(col, idx, station)
    LOOP
        UPDATE projects p
        SET workflow = jsonb_set(
            p.workflow, ARRAY['stations', spot.col, spot.idx::text],
            (p.workflow #> ARRAY['stations', spot.col, spot.idx::text]) || o.thinking)
        FROM (SELECT DISTINCT ON (project_id) project_id, thinking FROM old_thinking
              WHERE station = spot.station AND thinking <> '{}'::jsonb
              ORDER BY project_id) AS o
        WHERE o.project_id = p.id;
    END LOOP;
END
$$;
