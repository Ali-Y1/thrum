-- ADR-0069: who made an item wait for another, and why. Staff make a link by hand (ADR-0007); a
-- passing plan or spec may declare one, which the board applies for its agent, with the station
-- that said so, its artifact and its reason. NULL `set_by`: a link the board made itself when a
-- spec's parts were filed, or one from before this migration that no `blocked` entry tells of.
ALTER TABLE item_blockers
    ADD COLUMN set_by      text CHECK (set_by IN ('staff', 'agent')),
    ADD COLUMN set_by_user uuid REFERENCES users (id) ON DELETE SET NULL,
    ADD COLUMN station     text,
    ADD COLUMN artifact_id uuid REFERENCES artifacts (id) ON DELETE SET NULL,
    ADD COLUMN reason      text;

-- The links that stand say what the timeline already knows of them: the latest `blocked` entry
-- of each, which only staff could write before this migration.
UPDATE item_blockers b
SET set_by = 'staff', set_by_user = e.actor_user_id
FROM (
    SELECT DISTINCT ON (ev.item_id, ev.data ->> 'by')
           ev.item_id, ev.data ->> 'by' AS blocker_key, ev.actor_kind, ev.actor_user_id
    FROM events ev
    WHERE ev.kind = 'blocked'
    ORDER BY ev.item_id, ev.data ->> 'by', ev.id DESC
) e
JOIN items blocker ON blocker.key = e.blocker_key
JOIN items waiting ON waiting.id = e.item_id AND waiting.org_id = blocker.org_id
WHERE b.item_id = e.item_id AND b.blocker_id = blocker.id AND e.actor_kind = 'staff';
