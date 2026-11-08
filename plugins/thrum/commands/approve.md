---
description: Approve what a thrum item waits for (its plan or its spec); the next station starts
argument-hint: <item key>
allowed-tools: Bash(thrumctl show:*), Bash(thrumctl approve:*)
---

Run `thrumctl approve $ARGUMENTS`, then say what was approved and which station starts now
(a spec after a plan, the build after a spec). When it is refused because decisions are open,
show them (`thrumctl show`) and offer `/thrum:decide`.
