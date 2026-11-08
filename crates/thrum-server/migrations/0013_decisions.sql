-- ADR-0018: the decisions a station asks staff, one row per decision of an accepted
-- artifact. A needs_human artifact's decisions block (the item waits for the answers); a
-- passing plan's or spec's are open (staff answer them before they approve it). A new run of
-- the same station on the item drops that station's open decisions.

CREATE TABLE decisions (
    id          uuid PRIMARY KEY,
    item_id     uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    artifact_id uuid NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    station     text NOT NULL,
    -- The artifact's id for the decision (`adr-number`), unique in the artifact.
    key         text NOT NULL CHECK (key ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    question    text NOT NULL CHECK (btrim(question) <> ''),
    why         text,
    -- [{label, effect, recommended}], as the artifact asked them.
    options     jsonb NOT NULL CHECK (jsonb_typeof(options) = 'array'),
    -- A free-text answer is allowed.
    other       boolean NOT NULL,
    blocking    boolean NOT NULL,
    status      text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'answered', 'dropped')),
    -- The answer: the chosen option's index, or the person's own text; a note with either.
    choice      int CHECK (choice >= 0),
    other_text  text CHECK (btrim(other_text) <> ''),
    note        text CHECK (btrim(note) <> ''),
    answered_by uuid REFERENCES users (id) ON DELETE SET NULL,
    answered_at timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now(),
    -- The lesson the answer proposed ("Apply to future items").
    lesson_id   uuid REFERENCES station_lessons (id) ON DELETE SET NULL,
    UNIQUE (artifact_id, key),
    -- Answered exactly when it has an answer time, and then exactly one of choice and text.
    CHECK ((status = 'answered') = (answered_at IS NOT NULL)),
    CHECK (status <> 'answered' OR ((choice IS NULL) <> (other_text IS NULL))),
    CHECK (status = 'answered' OR (choice IS NULL AND other_text IS NULL AND note IS NULL))
);
CREATE INDEX decisions_by_item ON decisions (item_id, status);
CREATE INDEX decisions_by_status ON decisions (status, created_at DESC);
