-- ADR-0081: a pull request in a GitHub stack is merged through GitHub's asynchronous merge,
-- which runs in the background. The request GitHub gave the board (`details.uuid` of
-- `PUT /repos/{o}/{r}/pulls/{n}/merge-async`) while it runs: a `merging` row that has one is
-- looked at again until GitHub says the merge landed or failed.
ALTER TABLE board_merges ADD COLUMN github_request text;

-- The refusals of the plain merge for a stacked pull request were not GitHub refusing the
-- merge but the board calling the wrong endpoint: they get another chance at the same head.
-- Only that answer; every other refusal stays.
DELETE FROM board_merges
WHERE state = 'refused'
  AND reason LIKE '%Merging stacked PRs via this endpoint is not supported%';
