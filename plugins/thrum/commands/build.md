---
description: Build a thrum item's approved spec in this session (the build station, without a runner), then answer the board
argument-hint: <item key, e.g. AC-1>
---

Run thrum's build station for item **$ARGUMENTS** here, in this session, with the person
watching. Use the `thrum` skill for thrumctl and for how a station is answered.

1. Take the job: `thrumctl claim $ARGUMENTS build`. Read the `prompt.md` it names, the
   approved spec (`spec.md` in the same folder) and every file in its `attachments/`.
   - **The item is split into parts** (the claim says its work is in its parts): build the
     parts instead, one per `/thrum:build` (`/thrum:build AC-11.1`). `thrumctl show
     $ARGUMENTS` lists them as rows, with what each waits for.
   - **The build waits** for another item or part (the claim is refused with "waits for
     AC-2 to be merged"): look at that item's pull request with `gh pr view <url> --json
     state,mergedAt`. When it is merged, tell the person and, on their yes, run
     `thrumctl unblock $ARGUMENTS AC-2 --reason "<the PR> is merged"`, then claim again.
     When it is not merged, stop: say what it waits for. A part that stacks on another
     waits only for that part's build to pass.
   - **The brief says "No approved spec"** (the item was built outside the board and sent
     back to be fixed): there is no `spec.md` and there are no Tasks. Fix what
     "Feedback from review" names on the item's branch as it stands, with new commits on top
     of its pull request's; write no `specs/<KEY>/spec.md`, and in step 5 push to the branch,
     whose pull request is open already. Do not redo or widen the work.
2. Find the repositories the spec touches among the person's own checkouts (ask if you
   cannot tell where one is). Start from this session's folder: the person pasted
   `/thrum:build` (the board's "Copy for Claude") into the session they chose for it, so
   when its `git remote get-url origin` is the part's repository, work there; when it is
   another repository, say so before changing anything. **A part changes one repository only**: the brief's
   "This part" names it and its tasks. Read the others, change nothing there. Read each one's CLAUDE.md and follow it: how branches are
   made, the commit convention, the gates, the pull request body.
3. In each repository you change, work on the branch the brief's "The branch" names
   (`thrum/ac-1`, a part's `thrum/ac-11.1`), without
   upstream tracking, in a worktree when the repository's rules ask for one. It says what to build on:
   - the up-to-date default branch, for an item or a part at the bottom of its stack;
   - **a stacked part's base**, the branch of the part below it: make a new branch from
     `origin/<base>` (the lower part's diff is then in your tree; do not redo it). When the
     branch exists already, continue it, and when `origin/<base>` has commits it lacks (the
     part is behind), `git merge --no-ff origin/<base>` first. Never rebase, reset or
     force-push. On a conflict, stop and answer `needs_human` with a `## Handover` naming
     the files, unless the person resolves it with you.
   Write the spec there as `specs/<KEY>/spec.md` and commit it with the code.
4. Do the spec's Tasks in order. A task that has to wait for something outside this run (a
   merge, a published package, a deployment) stays undone: list it under `## Remaining`.
   Run the repository's own gates and keep their commands and counts for `## Tests`.
5. Push each branch with an explicit refspec (`git push -u origin HEAD:refs/heads/<branch>`),
   never with force, and open a **draft** pull request (`gh pr create --draft`) with a body
   in the repository's convention. Its base is the part's base for a stacked part
   (`--base <base>`), else the default branch; a part's title starts with its stack place,
   `[api 2/2] <title>`. `/build` is the person asking for that push and pull request; still
   stop and ask if the repository's rules or the person say otherwise. Never merge; a stack
   is merged bottom up, with merge commits, by a person.
6. Answer the job with `thrumctl submit`: verdict `pass` with `## Changes`, `## Tests`
   (and `## Remaining` when some tasks wait), one `--link pull_request=<url>` per pull
   request; `fail` with `## Reason` when it cannot be built; `needs_human` with
   `## Handover` when a person has to decide first, and the choice as decisions
   (`--decisions-file`, the `thrum` skill's "Decisions"): the build runs again once staff
   answer. On a pass you may set the check's
   thinking: `--next-model <haiku|sonnet|opus> --next-effort <low|…|max>`, light for a small
   diff, careful for a migration.
7. Tell the person what was built, the pull requests, and what remains.
