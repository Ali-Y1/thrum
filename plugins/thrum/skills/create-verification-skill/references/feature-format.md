# The feature file format (`feature/v1`)

What a project's `.thrum/features/` holds, and the rules the board parses it by. The verify skill a
project generates reads and writes these files; verify stations, specs and the person's own
verification read them too.

## Where

In each product repository, on its default branch:

- `.thrum/features/README.md`: the index. It holds the baseline preconditions, the driving
  conventions, the proof rules, and the list of features as `- [Title](./slug.md) one line`.
- `.thrum/features/<slug>.md`: one feature per file. `slug` is `[a-z0-9][a-z0-9-]{0,63}` and equals
  the file name and the frontmatter `id`.

The board reads them from the **default branch** of every repository of the project, the way it
reads `.thrum/contract-paths` and `.thrum/commands`; a branch's copy is what that branch proposes.
A pull request that changes a feature file is reviewed with the code. Once it is merged,
`thrumctl features refresh ORG PROJECT` makes the board read the new files without waiting.

## One feature file

```markdown
---
id: create-note
title: Create a note
area: Notes
screens: [notes, note-editor]   # optional: slugs of the board's feature-map entries it uses
---

# Create a note

One paragraph: the user-visible behaviour, from the user's point of view.

## Sub-features

- `create-open` opens a blank editor.
- `create-save` saves a title and a body.

## How to get to it (user POV)

- The `New note` button in the toolbar.

## Driving it

Preconditions:

- Notes is up, and Doctor passed on the chosen target.

- **Open the editor.** Choose `New note`. Handle: button `New note`. Expect: a form named `Note editor`.
- **Save.** Type a title, choose `Save note`. Handle: button `Save note`. Expect: a status `Note saved`.

## Proof

- End state: the note list has the new title.
- Second view (read-only): reopen the note from `All notes`; title and body match.
- Side effects: one note record more; nothing else changed.

## Gotchas

- None known.
```

## Rules

- **Frontmatter** is YAML with `id`, `title`, `area` (required) and `screens` (optional, a list of
  the board's feature-map entry slugs). Unknown keys are refused.
- **The H1** equals the frontmatter `title`. One paragraph follows it.
- **H2 sections**: exactly these five, in this order: `Sub-features`, `How to get to it (user POV)`,
  `Driving it`, `Proof`, `Gotchas`. `Gotchas` may say `- None known.`
- **Sub-features**: list items that start with a backticked ID `[a-z0-9][a-z0-9-]{0,63}`, unique
  within the file. These are the units a verification reports on.
- **Driving it** starts with `Preconditions:` and its list. Each step is a list item
  `**Name.** action. Handle: … Expect: …`; `Expect:` is required on every step. The action may be
  left out when the bold name says it and a `Handle:` is given (`**Choose the branch.** Handle: …
  Expect: …`). `Handle:` names the
  stable handle the step uses (a role and accessible name, a route, a command, a prompt string).
- **Proof**: at least one item. A feature whose steps **change data** needs a `Second view` item:
  the stored result read back through a different, read-only view than the one that wrote it.
- Labels and handles only, never real data. Test data is invented and named as the project's
  context says.
- Parsing is strict and lists every problem at once (file and line). A file with problems is not
  used, and the board shows its problems to staff; the other files still count.

## A verification's result, per sub-feature

| Result | Means |
|---|---|
| `proved` | the steps ran through the entry point named, and the proof held, the second view included |
| `failed` | a step ran and showed something other than its `Expect:`, or the proof did not hold |
| `unreachable` | a precondition could not be met; say which, and the route tried |
| `not_run` | not attempted in this run; say why |

A proof through one entry point does not count for another one the file lists: each entry point
is proved on its own or reported as not run.

## Doctor on a shared environment

A project may name, per repository, how to read what its stage (or test) environment runs: a URL
and a JSON pointer to a commit sha (`https://stage.example.com/api/version` → `/git_sha`).

- Before driving anything, the deployed commit must **contain** the commit under test:
  `git merge-base --is-ancestor <commit under test> <deployed sha>` in a clone that has both
  (`git fetch origin` first).
- If it does not yet, the run is **waiting for deploy**: not a fail, not a question for a person.
  Run again later.
- Sign-in working is part of the doctor too.
