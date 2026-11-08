---
description: Answer what a thrum station asks staff to choose (a decision); a held station runs again
argument-hint: [<item key> [<decision key or id>]]
allowed-tools: Bash(thrumctl decisions:*), Bash(thrumctl show:*), Bash(thrumctl decide:*)
---

Help the person answer thrum decisions. Use the `thrum` skill.

1. With no arguments, run `thrumctl decisions` and show the open ones; with an item key, run
   `thrumctl show <key>` and show its decisions.
2. For the decision they pick, give the question, why it matters, each option with its effect
   (the recommended one marked) and whether an answer of their own is allowed. Never choose
   for them.
3. Answer with what they chose: `thrumctl decide <key> <decision key> --choice <n>` (n counts
   from 1), or `--other "<their words>"`; add `--note "…"` when they gave a reason, and
   `--lesson` only when they want it applied to future items.
4. Say what happened: decisions still open, or the station that runs again now.
