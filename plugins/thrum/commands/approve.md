---
description: Approve what a thrum item waits for (its plan or its spec); the next station starts
argument-hint: <item key>
allowed-tools: Bash(thrumctl show:*), Bash(thrumctl artifact:*), Bash(thrumctl approve:*)
---

Unless the person has just read it here, first show what they approve: `thrumctl show
$ARGUMENTS` says what the item waits for, and `thrumctl artifact $ARGUMENTS plan` (or `spec`)
gives it in full; ask them to confirm. Then run `thrumctl approve $ARGUMENTS`, then say what was approved and which station starts now
(a spec after a plan, the build after a spec). When it is refused because decisions are open,
show them (`thrumctl show`) and offer `/thrum:decide`.
