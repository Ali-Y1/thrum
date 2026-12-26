# Decisions

One file per decision that changes what thrum does, allows or stores: `ADR-NNNN-<slug>.md`, an
architecture decision record. It says why, so a later reader can tell a deliberate choice from an
accident, and can change it knowingly.

The numbers start at 0093. Decisions 0001 to 0092 were made before the open-source release, in a
private repository; their rulings are the rows of [section 14 of the plan](../PLAN.md#14-decided),
and the code says what they built.

## Writing one

Copy the outline below into the next free number. It is **proposed** while the change is being
made, **accepted** in the pull request that ships it, and from then on it changes only by a later
ADR that supersedes or amends it (say which, in both files). The same pull request adds a row to
section 14 of the plan and to the table here, and its commits carry `Decision: ADR-NNNN`.

Write it for someone outside the project: no customer, person or company names beyond the
project's own, and the examples' org `AC` and `kim@example.com` where an example needs one.

```markdown
# ADR-NNNN: <the decision, as a sentence>

- Status: proposed
- Date: YYYY-MM-DD
- Amends / supersedes: ADR-NNNN (or none)

## Context

What is true now, what goes wrong or is missing, and what limits the choice.

## Decision

What is decided, precisely enough to check the code against: endpoints, formats, settings,
limits, and who may do what.

## Options not taken

Each with the reason it lost.

## Consequences

What gets better, what gets worse or costs more, and what has to follow.
```

## Records

| ADR | Decision | Status |
|---|---|---|
