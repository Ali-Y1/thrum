---
description: Review what a thrum org's stations learnt from feedback, and accept, edit or reject each proposed lesson
argument-hint: <org key, e.g. AC>
allowed-tools: Bash(thrumctl lessons:*), Bash(thrumctl lesson:*), Bash(thrumctl station show:*), Bash(thrumctl sort proposals:*), Bash(thrumctl sort accept:*), Bash(thrumctl sort reject:*)
---

Review the proposed lessons of org **$ARGUMENTS** with the person. Use the `thrum` skill.

1. `thrumctl lessons $ARGUMENTS --status proposed`. For each lesson, show its station, its
   text, and the feedback it came from (`from AC-1: "…"`).
2. For each one, recommend: accept as is, accept with a better wording (general, short, an
   instruction the station can follow on any item), or reject (it only concerns that item, or
   it contradicts an active lesson: check `thrumctl lessons $ARGUMENTS --station <s> --status
   active`).
3. Act only on the person's decision: `thrumctl lesson accept $ARGUMENTS <id> [--text "…"]`
   or `thrumctl lesson reject $ARGUMENTS <id>`.
4. The sort learns too: `thrumctl sort proposals $ARGUMENTS`. For each proposal
   still `proposed`, show its score table (agreement and auto-set, now and with the draft),
   its regressions and its changed lines, and recommend accepting or rejecting it (a draft
   that raises a threshold trades auto-set labels for more decisions). Act only on the
   person's decision: `thrumctl sort accept $ARGUMENTS <id> [--file F] [--note "…"]` or
   `thrumctl sort reject $ARGUMENTS <id> [--note "…"]`.
5. Finish with what each station now follows, and the sort file's version.
