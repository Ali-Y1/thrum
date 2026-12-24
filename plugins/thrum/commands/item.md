---
description: Show one thrum item: state, contract, latest station results, moves, conversation
argument-hint: <item key>
allowed-tools: Bash(thrumctl show:*), Bash(thrumctl artifact:*), Bash(thrumctl download:*)
---

Run `thrumctl show $ARGUMENTS` and give the person the item: where it stands, what the
latest plan, spec or build said, its parts (rows, with their stack place and pull
requests) or, for a part, its branch and what it builds on, what each station's next run
gets (its thinking), its decisions (open ones first, with their options and the
recommended one; `/thrum:decide` answers them), what it follows up or the follow-ups filed
from it (`/thrum:followup` reports a problem with a shipped item), what they may do
next, and the conversation (mention any screenshots; `thrumctl download` saves one to look
at). When they ask for a plan, a spec or a review in full, `thrumctl artifact KEY STATION`
gives it.
