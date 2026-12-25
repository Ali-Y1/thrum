-- ADR-0056: two project settings that take staff touches out of an item's way.
-- `approve_plans` off: a plan that passes with no open decisions takes the item to Spec by
-- itself, and staff approve the spec only. On (today's way) unless staff turn it off.
-- `ready_after_build` on: the board marks the draft pull requests a passing build linked ready
-- for review on GitHub, and the item moves to Review as when a person does. Off unless set.
ALTER TABLE projects ADD COLUMN approve_plans boolean NOT NULL DEFAULT true;
ALTER TABLE projects ADD COLUMN ready_after_build boolean NOT NULL DEFAULT false;
