# Skeleton of a generated verify skill

The shape `.claude/skills/verify-<app>/SKILL.md` takes. Every `<…>` is replaced by what the
interview found in the repository; a section that has nothing to say for this app says why in one
line (a library has no Launch). No placeholder survives into the written skill.

````markdown
---
name: verify-<app>
description: Drive <app>'s <surface> the way a user does and prove a feature works, locally or on <the shared environment's name>. Use to verify a change, answer a verify job, or reproduce a reported bug in the running app.
---

# Verify <app>

<One paragraph: what the app is, its primary surface, the other surfaces this skill does or does
not drive.> The features to prove are in `.thrum/features/` (index: `.thrum/features/README.md`,
format `feature/v1`). Read the index, then the feature file, before driving.

## Targets

| Target | What it is | Launch | Doctor | Test data |
|---|---|---|---|---|
| local | <the dev stack this skill starts> | yes, below | local doctor | anything, in the run's own data dir |
| <stage> | <its address, from the project's context> | never | shared doctor | only <what the project's context allows> |

Pick local unless the job asks about what is deployed. On <stage> this skill never starts, stops,
restarts, resets or migrates anything, and never kills a process.

## Launch (local only)

<Exact command(s) from an empty data dir: dependencies, migrations, seed data. Where each run's
state lives (`RUN_DIR=…`). Ports, and how a second instance gets its own.>
Ready when: <a usable state: a log line, a page that answers with the seeded data, a prompt>.

## Doctor

Run before the first drive, after anything surprising, and after every failed drive.

- **Local:** <process started by this run is up, on the port this run owns, the expected build or
  commit, sign-in with the seeded user works>. `<helper> doctor`.
- **<stage>:** read the deployed commit from `<url>` at `<JSON pointer>`; `git fetch origin`, then
  `git merge-base --is-ancestor <commit under test> <deployed sha>`. Not an ancestor yet: the run
  is waiting for deploy, which is no failure; stop and say so. Then sign in with <the credential
  the project names, read from the environment by name> and check <one read-only call or page>.

## Drive

<The harness: the repository's own first (its end-to-end specs, scripts, a debug port), else a
generic one (a browser through Playwright or CDP for web and Electron, tmux or a PTY for a CLI or
TUI, curl for a service). Real handles from this repository: ARIA roles and names, data
attributes, routes, prompt strings. Each command shown with its invocation.>

## Evidence

<Where proof files go (`$RUN_DIR/evidence/<feature id>/<sub-feature id>…`) and what each kind is:
screenshot plus ARIA snapshot, terminal transcript with exit code, response body with its request
id, the stored row read back.>

Proof standards: the real user path, never internal setters or test-only endpoints; the action
and the state it produced, not only the final screen; side effects checked (files, rows, messages)
beside what is visible; a data change read back from a second, read-only view; mocks only where a
production boundary already isolates the external system; a dry-run or test mode observed for
what it really skips.

## Report

One line per sub-feature of each feature driven: `<feature id>/<sub-feature id>`, then
`proved`, `failed` (the step and what it showed), `unreachable` (the unmet precondition and the
route tried) or `not_run` (why), then the entry point and the proof files. A proof through one
entry point never stands for another.

## Cleanup

<Stop what this run started, by the PID or session name it recorded, never by process name.
Remove the run's data dir and scratch state; delete the test data it created on <stage>. Keep
`$RUN_DIR/evidence/`, and check after cleanup that it is still there.>

## Helpers

<Each script under `.claude/skills/verify-<app>/scripts/`, executable, with its invocation:
`scripts/<helper> launch|doctor|browser …|cli -- …|cleanup`. None: say so.>
````
