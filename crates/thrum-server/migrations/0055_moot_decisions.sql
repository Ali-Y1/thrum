-- ADR-0078, once: drop the open decisions that the rule "an open decision does not outlive the
-- column it was asked in" would have dropped, had it held from the start.
--
-- What it changes: every open decision of a closed item becomes `dropped` ("the item
-- closed"); every open decision of an item in another column whose station does not run in
-- that column (by the org's workflow) becomes `dropped` ("the item is in <column>, where the
-- <station> does not run"). It keeps the decisions of the sort (placed in no column, its label
-- decisions settle themselves, ADR-0064), every one of an org whose workflow it cannot read,
-- and so the release's on an item in Ship. Each item with a drop gets one `decisions_dropped`
-- entry on its timeline per reason, as the board writes it. Answered and dropped decisions are
-- untouched. Idempotent: a second run finds nothing open to drop.
WITH moot AS (
    SELECT d.id, d.item_id, d.key, d.station, d.question,
           CASE WHEN i.state = 'close' THEN 'the item closed'
                ELSE format('the item is in %s, where the %s does not run', i.state, d.station)
           END AS reason
    FROM decisions d
    JOIN items i ON i.id = d.item_id
    JOIN orgs o ON o.id = i.org_id
    WHERE d.status = 'open'
      AND (i.state = 'close'
           OR (i.state IS NOT NULL
               AND d.station <> 'sort'
               AND jsonb_typeof(o.workflow -> 'stations') = 'object'
               AND NOT EXISTS (
                   SELECT 1
                   FROM jsonb_array_elements(coalesce(o.workflow -> 'stations' -> i.state,
                                                      '[]'::jsonb)) AS s
                   WHERE s ->> 'station' = d.station)))
),
dropped AS (
    UPDATE decisions d SET status = 'dropped'
    FROM moot m
    WHERE d.id = m.id
    RETURNING m.item_id, m.key, m.station, m.question, m.reason
)
INSERT INTO events (item_id, kind, actor_kind, data)
SELECT item_id, 'decisions_dropped', 'system',
       jsonb_build_object(
           'reason', reason,
           'decisions', jsonb_agg(jsonb_build_object('key', key, 'station', station,
                                                     'question', question) ORDER BY key))
FROM dropped
GROUP BY item_id, reason;
