---
description: Report a problem with a shipped or released thrum item; files a bug that follows it up
argument-hint: <item key> <what is wrong> [files…]
allowed-tools: Bash(thrumctl followup:*), Bash(thrumctl show:*)
---

From **$ARGUMENTS**, take the item key, what is wrong, and any file paths (screenshots). The
item must be in Ship or closed as done: a shipped item is never reopened, so a
problem found since is a new bug that points at it. In Test, fail the test instead; before
that, say it in the item's conversation (`/thrum:say`).

Write the report to a file: what happens, what should happen, where, and since when. Title
it `Problem after release: <the item's title>` unless the person gave a title. Run
`thrumctl followup <key> "<title>" --body-file <file> [--file <path>]...` and give the
person the new item's key: it is a bug in the same project and space, in the item's epic,
and its chat starts as for any item.
