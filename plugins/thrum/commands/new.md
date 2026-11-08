---
description: File a thrum item (a bug, a feature or a task); its intake starts
argument-hint: <bug|feature|task> <what it is about> [files…]
allowed-tools: Bash(thrumctl new:*), Bash(thrumctl projects:*), Bash(thrumctl show:*)
---

From **$ARGUMENTS**, take the kind (bug, feature or task; ask when it is not clear), what the
item is about, and any file paths (screenshots). An epic is `/thrum:epic` instead.

Write the body to a file: for a bug what happens, what should happen, where and since when;
for a feature or a task what should be true afterwards and why. Give it a short title. When
the org has several projects, run `thrumctl projects <org>` and pick the one it belongs to,
or ask. Run `thrumctl new <kind> "<title>" --body-file <file> [--project <slug>]
[--file <path>]...` and give the person the new item's key: its intake (the triage chat)
starts as for any item filed in the apps.
