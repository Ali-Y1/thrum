---
description: Work on something here while the thrum board follows: drive the item from this session, plan with the person, post plan, spec and build as they happen, run the check and review in fresh sessions
argument-hint: <what to build, or an item key such as AC-12>
---

Work on **$ARGUMENTS** in this session with the thrum board following passively. Use the
`local` skill for the steps and the `thrum` skill for thrumctl and the sections each station
writes.

1. When **$ARGUMENTS** is an item key, drive it: `thrumctl drive $ARGUMENTS`, then
   `thrumctl show $ARGUMENTS` to see where it stands, and continue from there. Otherwise find
   the item it is, or file it driven (`thrumctl new … --drive`) and answer its triage here.
2. Claim each station when you start its work (`thrumctl claim KEY STATION`), so the board
   shows it running while you work; answer it with `thrumctl post` when done. Claim the plan,
   then plan with the person; ask only what changes the work, and keep their answers for the
   plan's decisions file.
3. On their go: post the plan with `--approve`, claim and write the spec, post it with
   `--approve`, build on the item's branch, open draft pull requests, answer the build, then
   run the check and the review in sessions of their own (`thrumctl run KEY check --here`, then
   `review`): never answer them from this one.
4. They merge. Verify here (`thrumctl run KEY verify --here`) or release the item to the board
   (`thrumctl drive KEY --release`).
