-- ADR-0041: each reader chooses, per epic, whether its members stand in the board's columns or
-- stay grouped on its card. A row exists only once a person chose; no row reads as in the
-- columns. A view preference, not item data: no timeline entry, no event. It goes with its
-- user or its epic.
CREATE TABLE epic_board_views (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    epic_id    uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    in_columns boolean NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, epic_id)
);
CREATE INDEX epic_board_views_by_epic ON epic_board_views (epic_id);
