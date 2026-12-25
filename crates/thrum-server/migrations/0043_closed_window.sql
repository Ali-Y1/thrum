-- ADR-0054: the board hides items closed longer ago than its org's window. When an item
-- reached Close; filled for those already closed from their last move into Close, else the
-- last time they changed.
ALTER TABLE items ADD COLUMN closed_at timestamptz;
UPDATE items i SET closed_at = coalesce(
    (SELECT max(e.created_at) FROM events e
     WHERE e.item_id = i.id AND e.kind = 'moved' AND e.data ->> 'to' = 'close'),
    i.updated_at)
WHERE i.state = 'close';
-- The window, in days. NULL: the board host's THRUM_BOARD_CLOSED_DAYS (default 14).
ALTER TABLE orgs ADD COLUMN closed_days int CHECK (closed_days BETWEEN 1 AND 365);
