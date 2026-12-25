---
description: Answer what a thrum station asks staff to choose (a decision); a held station runs again
argument-hint: [<item key> [<decision key or id>]]
allowed-tools: Bash(thrumctl decisions:*), Bash(thrumctl show:*), Bash(thrumctl decide:*)
---

Help the person answer thrum decisions. Use the `thrum` skill.

1. With no arguments, run `thrumctl decisions` and show the open ones; with an item key, run
   `thrumctl show <key>` and show its decisions. A sort's label decision that says "the board
   takes the recommended option at …" settles itself then: list those apart, as
   needing an answer only when the recommended label is wrong.
2. For the decision they pick, give the question, why it matters, each option with its effect
   (the recommended one marked) and whether an answer of their own is allowed. Never choose
   for them.
3. Answer with what they chose: `thrumctl decide <key> <decision key> --choice <n>` (n counts
   from 1), or `--other "<their words>"`; add `--note "…"` when they gave a reason, and
   `--lesson` only when they want it applied to future items.
4. Say what happened: decisions still open, or the station that runs again now.

When they ask to take the recommended option for all of an item's decisions: run `thrumctl
decide <key> --recommended --dry-run`, show the list it prints (each question → the option,
its effect under it, and the decisions it would leave open), and only after they say yes to
that list run `thrumctl decide <key> --recommended`. Never do this unasked, and never for
more than the item they named.
