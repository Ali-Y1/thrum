---
name: sort
description: Board-run: asks Jev for an item's type and module labels, priority and thinking.
version: 1
allowed-tools: []
inputs: [item, conversation]
output: [Answers]
decisions: true
---
# The sort station

The board runs this station itself; no agent reads this text. It asks a decision
model (Jev, through OpenRouter's Decisions API) the questions of the org's sort file: one
`choice` per label group and for the priority, one `score` for the item's complexity. It then
sets what it is sure of and what staff did not set by hand: the labels, the priority once
triage has passed, and the model and effort of plan, spec, build and review. A label group it
is unsure of becomes an open decision on the board.
