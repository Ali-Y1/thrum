---
name: create-verification-skill
description: "Generate a project-local verification skill (.claude/skills/verify-<app>/) that drives the app the way a user does, locally and on a shared stage, plus the project's first feature files in .thrum/features/ (feature/v1), seeded from the thrum board's feature map when the project has one. Any language, framework or platform. Use for /thrum:create-verification-skill, \"make a verify skill for this repo\", or when a project has no scripted way to prove UI, CLI or service behaviour."
disable-model-invocation: true
---

# Create a verification skill

Adapted from Cursor's pstack `create-verification-skill` (github.com/cursor/plugins,
`harness/pstack`, MIT License: `../pstack-LICENSE`), for Claude Code and thrum: the skill goes to `.claude/skills/`, and its feature
map is the repository's `.thrum/features/`, the files the board, the verify station and every
later run share.

A serious project needs a scripted way to drive the real app and prove behaviour: launch it,
exercise a feature the way a user would, capture evidence. This skill writes that as a
project-local skill, `.claude/skills/verify-<app>/SKILL.md`, and seeds the features it proves in
`.thrum/features/`. You write for the next agent, not for a person: it reads the skill cold,
mid-task, and has never seen the app.

Read these before writing anything:

- [`references/feature-format.md`](references/feature-format.md): the `feature/v1` rules, the
  per-sub-feature results and the shared-environment doctor. The board refuses a file that breaks
  them.
- [`references/verify-skill-skeleton.md`](references/verify-skill-skeleton.md): the shape of the
  generated skill.
- [`references/feature-map-example/`](references/feature-map-example/): a finished index and two
  features for a neutral app.

## 1. Interview the repo, not the user

Answer these from the codebase (its README, `CLAUDE.md`, `AGENTS.md`, package scripts, Makefile,
compose files, CI) and ask the person only what you cannot observe:

- **Surface:** what does a user touch? A web UI, a CLI or TUI, a desktop or mobile app, an API, a
  library? Several: pick the primary one and note the rest.
- **Run:** how does the app start locally? Prefer the repository's own documented dev command.
  Note ports, environment variables, migrations, seed data, sign-in.
- **Drive:** how can an agent work it? The repository's own harnesses first (Playwright or Cypress
  specs, expect scripts, PTY helpers, curl-able endpoints, a debug port); only then a generic
  recipe: a browser through Playwright or CDP for web and Electron, tmux or a PTY for a CLI or TUI,
  plain HTTP for a service.
- **Observe:** what evidence can be captured? Screenshots, ARIA snapshots, terminal transcripts,
  response bodies with request ids, logs, exit codes, stored state.
- **Isolate:** can two instances run side by side (ports, data dirs, profiles)? If not, the
  generated skill says so and refuses to double-drive one: that beats corrupting the person's
  session.
- **Shared environment:** is there a stage or test deployment that verification uses? Where is it,
  how does one sign in (the secret's name, never its value), what test data may a run create and
  how is it named, and how does one read the commit it runs (a version endpoint and the JSON
  pointer to its sha)? The project's thrum context answers most of this when there is one
  (`thrumctl context <ORG> --project <PROJECT>`), with the repository's root instructions.
- **Board:** is the project on a thrum board? Look for `.thrum/` in the repository, an org and
  project named in its instructions, or ask once. `thrumctl projects <ORG>` lists the slugs.

If the checkout does not build or start as it is, fix that first or report it precisely before
generating: a skill written against a broken base teaches wrong steps. When an irrelevant missing
asset blocks startup (a static dir the API never serves, a sample config), the generated skill may
create it, marked as verification scaffolding, and remove it in Cleanup.

## 2. Generate the skill

Write `.claude/skills/verify-<app>/SKILL.md` in the shape of the skeleton, with YAML frontmatter
(`name: verify-<app>` and a `description` that names the app, the surface and when to reach for
it; without frontmatter the skill never registers; leave model invocation on so verify sessions
load it). Every section is grounded in what the interview found, with no placeholder left:

- **Targets:** the local dev stack, and the shared environment when there is one, each with what
  this skill may do there. On a shared environment the skill never launches, stops, restarts,
  resets or migrates anything and never kills a process; it uses only the test data the project's
  context allows, named as it says.
- **Launch (local only):** the exact command that starts the app for verification, and how to tell
  it is ready. Launch reaches a usable state from an empty data dir, migrations and seed data
  included. Ready means usable, not that a process answers: a database health check can pass while
  its init scripts still run. For a short-lived CLI or TUI there is no server to keep alive: Launch
  builds the binary (or installs dependencies) once, then each drive starts in its own isolated PTY
  or tmux session.
- **Doctor:** one read-only check that answers "is this instance worth driving?". Locally: the
  process this run started is up, on the port it owns, with the expected build, and sign-in works.
  On the shared environment: the deployed commit read as the project names it must contain the
  commit under test (`git merge-base --is-ancestor`); when it does not yet, the run is **waiting
  for deploy**, which is neither a failure nor a question for a person; then sign-in works. An
  agent runs Doctor first, and again whenever anything looks off.
- **Drive:** the harness recipe with real selectors and commands from this repository, not
  examples. Stable handles (ARIA roles and names, data attributes, prompt strings, routes) over
  coordinates and tab order.
- **Evidence:** what to capture for a proof and where it goes, by feature and sub-feature ID. The
  proof standards: exercise the real user path, never internal setters or test-only endpoints;
  capture the action and the state it produced, not only the final screen; check side effects
  (files written, rows inserted, messages sent) beside what is visible; read a data change back
  from a second, read-only view; mocks only where a production boundary already isolates the
  external system. When the safe path is a dry-run or test mode, observe what it really skips
  (files, network, git refs) instead of trusting its name.
- **Report:** one result per sub-feature driven: `proved`, `failed`, `unreachable` (with the unmet
  precondition and the route tried) or `not_run`. A proof through one entry point never counts for
  another. When the session answers a thrum verify job (claimed with `thrumctl claim <KEY>
  verify`), these results go into the answer as that job's brief asks, sent with `thrumctl submit`;
  the skill names no format of its own for that.
- **Cleanup:** tear down what the run created. Never kill by process name; kill what you started,
  by the PID or session name you recorded. Delete the test data a run created on the shared
  environment, never anything else there. Cleanup removes instances and scratch state, never the
  evidence: proof files survive it, in a place the skill names.
- **Helpers:** a script the skill ships lives in `.claude/skills/verify-<app>/scripts/`, is
  executable, and its invocation is in the skill body. A helper the reader has to reverse-engineer
  is not a helper.

## 3. Seed the features

Write `.thrum/features/README.md` and one file per user-facing feature you can identify, the top
three to five to start, in the `feature/v1` format and the shape of the example: the index holds
the baseline preconditions (one line each for the local and the shared target), the driving
conventions, the proof rules and the list; each feature file holds its frontmatter, the H1 equal
to its title, one paragraph, then `Sub-features`, `How to get to it (user POV)`, `Driving it`,
`Proof` and `Gotchas`, in that order.

**Where the features come from.** On a thrum board, start from its feature map (staff can read it):

```
thrumctl map show <ORG> <PROJECT>             # the screens as a tree, how each is reached
thrumctl map show <ORG> <PROJECT> <entry>     # one screen in full: its actions and where each leads
thrumctl map flows <ORG> <PROJECT>            # the named flows
thrumctl map flow show <ORG> <PROJECT> <flow> # one flow's steps: the screen and the action on it
```

A flow is a strong candidate for a feature: its steps become `Driving it` steps, the screens it
crosses go in `screens:` (by the map's slugs), an action marked as changing data means the
feature needs a `Second view`, and an action's condition is a precondition or a gotcha. Check
every step against the source before writing it down: the map is what runs saw, not what the code
promises. Without a board, or for what the map lacks, take features from routes, commands, menus
and docs.

**What each file must hold.** Every step has an `Expect:`; every feature whose steps change data
has a `Second view` item in `Proof`; sub-feature IDs are unique within the file and each is a unit
someone can prove alone; labels and handles only, never real data; test data named as the
project's context says. If the seed data lacks a precondition a journey needs, the journey reports
`unreachable` and the reason goes in that feature's `Gotchas`. Never weaken a journey to make it
pass. The files are the project's maintained verification source: a proof that drives one
convenient entry point is incomplete when the file lists others.

Check every file by hand against `references/feature-format.md` before step 4: the frontmatter
keys and nothing else, `id` equal to the file name, the H1 equal to `title`, the five H2s in order,
`Preconditions:` first in `Driving it`, `Expect:` on every step, the `Second view`, the IDs.

## 4. Prove the generated skill before handing it over

Run its own instructions end to end once: Launch, Doctor, drive ONE mapped feature (one is enough;
the files exist so later runs cover the rest), capture its evidence, report its sub-features,
Cleanup. After Cleanup, confirm the evidence is still at the named place: a cleanup that eats the
proof fails this step. Fix what fails, and run the generated Cleanup after every failed iteration
too, so broken attempts strand no processes or ports. A generated skill that never ran is a draft,
not a deliverable.

Prove it on the local target. When the project has no local stack and only the shared one, prove
it there within its rules: Doctor (the deployed commit and sign-in), then one feature that needs
only allowed test data, then its cleanup. If you proved it in a stand-in for the real target (a
container for a fresh machine, a local stack for a remote one), list every setup step the stand-in
did that the target will not: those stay unverified until a run on the real target covers them.

## 5. Hand over

Commit the skill and the feature files as the repository's instructions say (branch, commit
convention, gates); push and open a pull request only when the person asks. The board reads
`.thrum/features/` from the default branch, so the new files count once they are merged; then
`thrumctl features refresh ORG PROJECT` makes the board read them at once. Tell the person which feature you
proved, on which target, where the evidence is, and what stayed unverified.

Point them at `/thrum:maintain-verification-skill` for keeping the skill and the features honest
as the app changes. Suggest a cadence only if they ask.
