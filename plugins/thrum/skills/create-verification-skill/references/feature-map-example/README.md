# Notes features

The maintained source for verifying what a user of Notes can do. Read this index before driving
the app, then use the matching feature file as the recipe. The verify skill is
`.claude/skills/verify-notes/SKILL.md`; it says how to launch, check and drive each target.

## Baseline preconditions

- **Local target.** `verify-notes launch` started Notes at `http://127.0.0.1:4173` with
  `NOTES_DATA_DIR=$RUN_DIR/data`, a fresh directory per run, so two runs never share state.
  Seeded notes: `Quarterly plan` (body `Draft budget`) and `Grocery list`.
- **Shared target.** The stage address and sign-in come from the project's context. Never launch,
  restart or reset it. Create only notes titled `VERIFY <run id> …`, as the project's context
  allows, and delete them after the run.
- `verify-notes doctor` passed on the target in use, and nothing else drives that local instance.

## Driving conventions

- Start every recipe from the baseline state unless its preconditions say otherwise.
- Prefer ARIA roles and accessible names over CSS selectors, DOM position or coordinates.
- Treat every command as literal; keep quoted names and flags unchanged.
- Browser actions go through `verify-notes browser`, terminal actions through
  `verify-notes cli -- <command>`.
- Put back what a mutation changed. Never remove proof files during cleanup.

## Proof rules

- Capture the user action and the state it produced, not only the final screen.
- UI proof is an ARIA snapshot and a screenshot with the app's name visible.
- CLI proof is the command, stdout, stderr and the exit code.
- A data change is proved again from a read-only second view of the stored value.
- Every proof file names the feature ID, the sub-feature ID and the entry point used.
- Report each sub-feature as `proved`, `failed`, `unreachable` (with the unmet precondition and
  the route tried) or `not_run`. A proof through one entry point never stands for another.

## Features

- [Create a note](./create-note.md) creates a note from the toolbar, the keyboard and the CLI, and cancels a draft.
- [Search notes](./search-notes.md) finds notes by title or body from the toolbar, the keyboard and the CLI.
