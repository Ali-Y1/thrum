-- ADR-0034: the sections of an item's latest passing plan and spec, each embedded, so a plan or
-- spec job finds the earlier work done like it and reads the part that matches. An artifact
-- never changes once stored, so a section's vector is stale only for another model; a newer
-- passing plan or spec of the item replaces its predecessor's sections.
CREATE TABLE artifact_chunks (
    artifact_id  uuid NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    -- `plan · Approach`, `spec · Design`.
    section      text NOT NULL,
    item_id      uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    org_id       uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    model        text NOT NULL,
    -- The section's opening, as a job shows it.
    excerpt      text NOT NULL,
    embedding    vector NOT NULL,
    embedded_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (artifact_id, section)
);

CREATE INDEX artifact_chunks_by_item ON artifact_chunks (item_id);
