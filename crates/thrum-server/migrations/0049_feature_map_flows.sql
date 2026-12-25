-- ADR-0071: the feature map becomes screens inside screens, the actions that lead from one to
-- the next, and flows: named paths through those actions. A survey also leaves what it saw a
-- way to and did not open (the backlog), which the next survey visits first.

-- A screen may live in another: a tab, a dialog or a form of its parent, one record of a list.
ALTER TABLE feature_map_entries
    ADD COLUMN kind   text NOT NULL DEFAULT 'page'
                      CHECK (kind IN ('page', 'record', 'tab', 'dialog', 'form')),
    -- The entry it lives in, by its slug; NULL: a screen of its own.
    ADD COLUMN parent text,
    -- How it is reached from its parent: 'click the "Ticket" tile'.
    ADD COLUMN step   text,
    ADD CONSTRAINT feature_map_entries_parent_fkey
        FOREIGN KEY (project_id, parent) REFERENCES feature_map_entries (project_id, slug),
    ADD CONSTRAINT feature_map_entries_parent_check CHECK (parent IS NULL OR parent <> slug),
    ADD CONSTRAINT feature_map_entries_step_check CHECK (step IS NULL OR parent IS NOT NULL);
CREATE INDEX feature_map_entries_by_parent ON feature_map_entries (project_id, parent)
    WHERE parent IS NOT NULL;

-- An action of an entry: a control, where it leads and whether it changes data. The list is
-- the entry's `actions` field (staff's or the runs', as a whole); whether each was seen or is
-- stale is an observation, nobody's.
CREATE TABLE feature_map_actions (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    entry_id        uuid NOT NULL REFERENCES feature_map_entries (id) ON DELETE CASCADE,
    -- Its place among the entry's actions.
    position        int NOT NULL,
    label           text NOT NULL CHECK (btrim(label) <> ''),
    kind            text NOT NULL DEFAULT 'button'
                    CHECK (kind IN ('menu', 'button', 'tab', 'tile', 'row', 'link', 'shortcut')),
    -- The entry it leads to; NULL: it stays on its entry, nobody took it yet, or that entry
    -- was removed.
    to_entry_id     uuid REFERENCES feature_map_entries (id) ON DELETE SET NULL,
    -- The state it leaves that entry in, named: 'saved as a draft'.
    state           text,
    changes_data    boolean NOT NULL DEFAULT false,
    -- What a person must know before it works.
    condition       text,
    status          text NOT NULL DEFAULT 'seen' CHECK (status IN ('seen', 'stale')),
    status_reason   text,
    seen_at         timestamptz,
    seen_job_id     uuid REFERENCES jobs (id) ON DELETE SET NULL,
    seen_item_id    uuid REFERENCES items (id) ON DELETE SET NULL,
    seen_survey_id  uuid REFERENCES feature_surveys (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
-- An action is known on its entry by its label, whatever its case.
CREATE UNIQUE INDEX feature_map_actions_by_label
    ON feature_map_actions (entry_id, lower(btrim(label)));
CREATE INDEX feature_map_actions_by_project ON feature_map_actions (project_id, entry_id, position);
CREATE INDEX feature_map_actions_by_target ON feature_map_actions (to_entry_id)
    WHERE to_entry_id IS NOT NULL;

-- The labels ADR-0066 kept become actions: buttons that lead nowhere known yet, seen when their
-- entry was. A label written twice on one entry keeps its first place.
INSERT INTO feature_map_actions (org_id, project_id, entry_id, position, label, seen_at,
                                 seen_job_id, seen_item_id, seen_survey_id)
SELECT e.org_id, e.project_id, e.id, a.ord::int - 1, btrim(a.label), e.seen_at, e.seen_job_id,
       e.seen_item_id, e.seen_survey_id
FROM feature_map_entries e
CROSS JOIN LATERAL unnest(e.actions) WITH ORDINALITY AS a (label, ord)
WHERE btrim(a.label) <> ''
ORDER BY e.id, a.ord
ON CONFLICT DO NOTHING;

-- A run's proposal of an entry's actions was a list of labels; it is a list of actions now.
UPDATE feature_map_entries e
SET proposals = jsonb_set(
        e.proposals,
        '{actions,value}',
        coalesce(
            (SELECT jsonb_agg(jsonb_build_object(
                        'label', btrim(l.label), 'kind', 'button', 'to', NULL, 'state', NULL,
                        'changes_data', false, 'condition', NULL) ORDER BY l.ord)
             FROM jsonb_array_elements_text(e.proposals -> 'actions' -> 'value')
                  WITH ORDINALITY AS l (label, ord)
             WHERE btrim(l.label) <> ''),
            '[]'::jsonb))
WHERE jsonb_typeof(e.proposals -> 'actions' -> 'value') = 'array';

-- The labels moved above; the column would be a second place to keep them.
ALTER TABLE feature_map_entries DROP COLUMN actions;

-- A flow: a named path through the map's actions. Its fields are staff's or the runs' as an
-- entry's are; whether a step still holds is read from the entries and actions it names.
CREATE TABLE feature_map_flows (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    slug            text NOT NULL CHECK (slug ~ '^[a-z0-9][a-z0-9-]{0,63}$'),
    title           text NOT NULL CHECK (btrim(title) <> ''),
    summary         text,
    -- [{ entry: slug, action?: label, note?: text }], in order.
    steps           jsonb NOT NULL DEFAULT '[]',
    staff_fields    text[] NOT NULL DEFAULT '{}',
    -- What a run walked otherwise: { field: { value, item_id?, item?, at } }.
    proposals       jsonb NOT NULL DEFAULT '{}',
    -- The verify that last walked it, and the item it walked it for.
    walked_at       timestamptz,
    walked_job_id   uuid REFERENCES jobs (id) ON DELETE SET NULL,
    walked_item_id  uuid REFERENCES items (id) ON DELETE SET NULL,
    edited_by       uuid REFERENCES users (id) ON DELETE SET NULL,
    edited_at       timestamptz,
    -- The map's version at its last change.
    version         int NOT NULL CHECK (version > 0),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, slug)
);

-- A change is an entry's or a flow's; `slug` is that one's.
ALTER TABLE feature_map_changes
    ADD COLUMN subject text NOT NULL DEFAULT 'entry' CHECK (subject IN ('entry', 'flow'));

-- What the last survey that reported saw a way to and did not open:
-- [{ label, where?, reason? }]. The next survey visits these first.
ALTER TABLE feature_maps
    ADD COLUMN backlog           jsonb NOT NULL DEFAULT '[]',
    ADD COLUMN backlog_at        timestamptz,
    ADD COLUMN backlog_survey_id uuid REFERENCES feature_surveys (id) ON DELETE SET NULL;
ALTER TABLE feature_surveys
    ADD COLUMN not_opened int NOT NULL DEFAULT 0 CHECK (not_opened >= 0);
