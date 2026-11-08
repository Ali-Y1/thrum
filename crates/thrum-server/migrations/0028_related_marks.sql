-- ADR-0034 §7: what people and the board say about whether two items are related, kept as the
-- golden set the related-items search is scored on. Staff tick or cross a similar item on the
-- item page (`staff`); the board marks a duplicate it closes or staff rule (`duplicate`, ADR-0033)
-- and a related item a passing plan or spec names (`cited`); marks loaded from elsewhere are
-- `import`. One mark per pair and source; the pair is ordered as found (item, then the item it
-- was found for).
CREATE TABLE related_marks (
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    item_id     uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    related_id  uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    verdict     text NOT NULL CHECK (verdict IN ('related', 'not_related')),
    source      text NOT NULL CHECK (source IN ('staff', 'duplicate', 'cited', 'import')),
    by_user     uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (item_id, related_id, source),
    CHECK (item_id <> related_id)
);

CREATE INDEX related_marks_by_org ON related_marks (org_id);
