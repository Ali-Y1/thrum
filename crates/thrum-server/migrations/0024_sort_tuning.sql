-- ADR-0032: the sort learns from staff's corrections. Every correction, answered decision and
-- confirmed mark is kept as an example; a tuning run drafts the org's next sort file, replays
-- the examples through Jev with the current file and the draft, and proposes the draft to staff
-- only when it scores higher.

-- What a sort run sent Jev and what Jev answered (also the artifact's file `state.json`), so a
-- correction made later, in any transaction, copies it into an example without asking again.
ALTER TABLE artifacts ADD COLUMN sort_state jsonb;

-- One example per item and question (`label:<group>`, `priority`, `complexity`); the latest
-- wins, except that a `confirmed` mark never replaces a correction or an answer.
CREATE TABLE sort_examples (
    org_id        uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    item_id       uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    question      text NOT NULL,
    source        text NOT NULL CHECK (source IN ('corrected', 'answered', 'confirmed')),
    -- The state the sort sent, its sort file version and its artifact.
    state         jsonb NOT NULL,
    sort_version  int NOT NULL,
    artifact_id   uuid REFERENCES artifacts (id) ON DELETE SET NULL,
    -- What Jev answered: the option (a complexity level's name), its confidence and every
    -- option's probability.
    answer        text NOT NULL,
    confidence    double precision NOT NULL,
    probabilities jsonb NOT NULL DEFAULT '{}',
    -- The right answer: an option as text; for thinking whose model and effort match no
    -- complexity level, the raw `{ station, model, effort }`, which the replay leaves out.
    truth         jsonb NOT NULL,
    recorded_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (item_id, question)
);
CREATE INDEX sort_examples_by_org ON sort_examples (org_id, source, recorded_at DESC);

-- A draft of the org's next sort file that scored higher than the current one on the replay.
CREATE TABLE sort_proposals (
    id               uuid PRIMARY KEY,
    org_id           uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- The sort file version it was drafted from; once the org saves another, it is stale.
    base_version     int NOT NULL,
    draft            jsonb NOT NULL CHECK (jsonb_typeof(draft) = 'object'),
    -- Per question and for each file: agreement, auto-set, auto-set agreement.
    scores           jsonb NOT NULL,
    -- The examples the current file got right and the draft gets wrong.
    regressions      jsonb NOT NULL DEFAULT '[]',
    -- The tuner's reason for each change.
    reasons          jsonb NOT NULL DEFAULT '[]',
    examples         int NOT NULL,
    cost_usd_micros  bigint NOT NULL DEFAULT 0 CHECK (cost_usd_micros >= 0),
    status           text NOT NULL DEFAULT 'proposed'
                     CHECK (status IN ('proposed', 'accepted', 'rejected', 'stale')),
    created_at       timestamptz NOT NULL DEFAULT now(),
    decided_by       uuid REFERENCES users (id) ON DELETE SET NULL,
    decided_at       timestamptz,
    note             text,
    -- Staff changed the draft before accepting it.
    edited           boolean NOT NULL DEFAULT false,
    -- The sort file version accepting it wrote.
    accepted_version int
);
CREATE INDEX sort_proposals_by_org ON sort_proposals (org_id, created_at DESC);
