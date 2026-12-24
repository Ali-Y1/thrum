-- ADR-0055: each reader may flatten the whole board: every epic's members as cards in their
-- columns and no epics lane. One row per person once they chose; no row reads as not flat. A
-- view preference, not item data: no timeline entry, no event. It goes with its user.
CREATE TABLE board_views (
    user_id    uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    flat       boolean NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
