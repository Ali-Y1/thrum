---
description: Show the thrum board (every org, or one) with what is working on each item
argument-hint: [org key] [--needs-you] [--epic <epic key>|none]
allowed-tools: Bash(thrumctl board:*)
---

Run `thrumctl board $ARGUMENTS` and show the person the board: the items by state (a split
item's parts are the indented rows under it, `AC-11.1 [api 1/2] …` with their pull request
and what they wait for, whether they are behind), which ones a station is working on or waits
for, and what waits for them: the board marks those items `▶` by who is looking:
for staff a plan or spec to approve or a station that held an item, for a reporter the chat's
questions, for a tester the test, and for anyone the questions on an item they filed. Other
waits say who they are for ("waits for the reporter", "waits for staff", "waits for a
tester"). For staff, the `▶` lines right under an org's heading are what needs them outside
the items: a runner that cannot work, since when and what fixes it ("Sign Claude
Code in again on runner ec2 …"; it resumes by itself), and the jobs no runner may take now,
with why; say them first. A merge wait may add "CI failed again: <jobs>": the board
reran the failed jobs once and they failed again. Mention open decisions too (`thrumctl
decisions`, staff). `--needs-you` (alias
`--mine`) lists only the marked items, under their epic when they have one. Epics come first,
as cards with their progress. Each reader chooses per epic where its members stand: in their columns (the default), each tagged with its epic (`AC-1 [AC-4] …`) while
the epic's card says how many cards it has there; or grouped, as the indented rows of the
epic's card, and not listed again under their column. `--epic AC-4` shows that epic's card
and its members in their columns only, `--epic none` the items in no epic. The person changes
the choice with `/epic columns` or `/epic group`.
