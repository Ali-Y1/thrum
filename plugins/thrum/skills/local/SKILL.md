---
name: local
description: Work on a feature, bug or task asked for in this terminal session while the thrum board follows passively. The item is driven from this session, so no runner races it; its triage, plan, spec and build are answered here and posted to the board, its check and review run here in fresh sessions with the runner's own process, the person's answers to your questions are recorded as decisions made, and their one "go" approves the plan and the spec. Use whenever the person asks this session to implement, fix or build something in a project that has a thrum board (acme api or web, thrum itself when it has one), even when they never mention the board, and for /thrum:local.
---

# Working locally, with the board following

The person works here as always: they ask for something, you plan it, ask the questions that
matter, they say go, you build, they merge. This skill puts each step on the board as it
happens, in the board's own format, so the item's page shows the whole story (plan, spec, the
questions and answers, the pull requests, the review, the evidence) without the person ever
opening it. The `thrum` skill holds the general rules (sections per station, parts, decisions,
findings); the repository's own CLAUDE.md wins over both.

**Driving** is what makes it work: while an item is driven from this session, no
runner and no GitHub Actions run takes its jobs, so every claim here succeeds. The drive lasts
four hours past your last claim, answer, heartbeat or move on the item; then the runners take
over from the last artifact. `thrumctl post KEY STATION …` answers a station's job, with
`submit`'s options (`--verdict`, `--summary`, `--body-file`, `--link`, `--decisions-file`,
`--findings-file`, `--previous-findings`, `--parts-file`, …): the job this session claimed, or, holding none, it claims
the waiting job and answers it in one call.

**Hold the station you work on**. The person watches the item move on the board while
you work: claim each station's job **when you start its work**, not when you are done
(`thrumctl claim KEY STATION`). While you hold it the card reads "Plan · writing the plan ·
<name>'s Claude Code" with its light pulsing, and the item page says the same; answer it with
`thrumctl post` when the work is done, and the item moves on. A station you work on without
holding it shows "waiting for <name>'s session" the whole time, then the item jumps.

## 1. Put it on the board, driven (before any plan)

- Look for the item first: `thrumctl board <ORG>` (and `thrumctl show KEY` for a candidate).
  The person may have named a key. An open item that is the same work: **drive it**,
  `thrumctl drive KEY`; it continues from where it stands (its triage or plan may have passed).
- Otherwise **file it driven**, in one call: `thrumctl new <bug|feature|task> "<title>"
  --body-file <file> --drive [--project <slug>]` (`--project main` on AC). The body says what
  the person asked, in their words, and why. Never file without `--drive`: a runner would take
  its triage within seconds.
- Answer its triage at once: `thrumctl post KEY triage --verdict pass --summary "…"
  --body-file <file>` with `## Directive` (what should be true afterwards, what is out of
  scope), `## Context` (where, with pointers), `## Verification` (how a person proves it on
  stage), `## Severity`.
- Tell the person the key in one line; nothing else about the board unless they ask.

## 2. Plan with the person, record their answers

- **Claim the plan before anything else**: `thrumctl claim KEY plan` (its `prompt.md` is the
  plan station's brief), before you read the code for it or ask the first question.
- Plan as you would anyway (plan mode when it is on). Ask only the questions whose answer
  changes what you build, with the options and your recommendation (AskUserQuestion).
- Keep each question and the answer in a decisions file, the person's answer under
  `answered`:

  ```json
  [{"id": "gates", "question": "…?", "why": "…",
    "options": [{"label": "…", "effect": "…", "recommended": true}, {"label": "…"}],
    "other": true, "answered": {"answer": "<the label they chose, or their own words>",
    "note": "<what they added, if anything>"}}]
  ```

  `id` is kebab-case; `answer` must be an option's label exactly unless `other` is true. Ten at
  most per answer. Never invent an answer they did not give; a question they left open stays
  in the plan's `## Risks`, not in the file.
- **On their "go"** (they accept the plan, say implement, start, go ahead), answer and approve
  both; their go is the approval for this item, given here:
  1. `thrumctl post KEY plan --verdict pass --summary "…" --body-file plan.md
     --decisions-file decisions.json --approve` (`## Approach`, `## Files`, `## Risks`,
     `## Size`): it answers the plan you claimed.
  2. `thrumctl claim KEY spec` at once, write the spec, then `thrumctl post KEY spec --verdict
     pass --summary "…" --body-file spec.md --approve`
     (`## Why`, `## Requirements` with Given/When/Then, `## Design`, `## Tasks` as
     `- [ ]` lines, `## Verification`). Work that needs several pull requests adds
     `--parts-file parts.json` (the `thrum` skill's Parts); one pull request needs none.
  A plan they did not accept is not posted: change it with them first.

## 3. Build here

- `thrumctl claim KEY build` (a split item: each part, `thrumctl claim AC-N.1 build`, bottom
  of each stack first). Read its `prompt.md` for **the branch** (`thrum/ac-N`, a part's
  `thrum/ac-N.1`) and what it builds on; work on that branch, as the repository's CLAUDE.md
  says (worktree, gates, commit convention). Long work: `thrumctl heartbeat <dir>` keeps the
  job and the drive.
- Open the pull requests as **drafts** (title and body by the repository's rules), then answer:
  `thrumctl submit <dir> --verdict pass --summary "…" --body-file build.md --link
  pull_request=<url>` (`## Changes`, `## Tests` with the commands and their counts). The board
  marks the drafts ready itself where the project asks it; never `gh pr ready` on
  your own in a repository whose rules forbid it.

## 4. Check and review, in sessions of their own

The session that wrote the work never judges it. When the item stands in Review
(`thrumctl show KEY`: "check waiting for <you>'s session"), run each station with the runner's own
process, on this machine, in the background (it can take as long as the station's budget):

- **Check**: wait for CI (`gh pr checks <url> --watch`), then `thrumctl run KEY check --here`.
- **Review**: once the check passed, `thrumctl run KEY review --here`. A fresh session reads the
  diff, the spec and the repository's rules, a verifier checks each blocking and major finding,
  and the review is posted on the pull request.
- A split item: per part key.

Each claims its job, answers the board and prints the artifact: show the person its summary and
findings as they are. Do not brief it, answer for it, or rerun it to get another verdict. If it
breaks before it answers, run the same command again. `thrumctl post` refuses a check or a review.

- A failing review sends the item back to Build by itself (in projects with `auto_fix`):
  claim the build again at once, fix on the same branch with new commits (never a rebase or a force
  push), submit, and run the check and the review again.

## 5. Merge, verify, done

- **The person merges**; never merge, never push to a default branch. The board never
  merges on its own what a session checked or reviewed, so the person always does.
  Their
  merge moves the item to Test.
- **Verify**: when the person wants it here, `thrumctl run KEY verify --here` once stage runs the
  merge: a fresh session follows the item's Verification and attaches its screenshots.
  It may run only the commands of `~/.config/thrum/allow` (one rule per line, as the runner's
  `--allow`; without the file, build and test commands alone; beside `$THRUM_CONFIG` when that is
  set). Its second line says how many rules it uses and from where: read it. When a run says a command needed
  an approval, tell the person which rule is missing and let them decide: never add one yourself.
  Otherwise hand it to the board: `thrumctl drive KEY --release`,
  and its verify runs there. Passing the test (`thrumctl move KEY ship`) stays the person's
  act unless they tell you to.

## Stopping halfway

If the session ends or the person moves on before the item reaches Test, say so and release
it: `thrumctl drive KEY --release`. The station you hold goes back to the queue with it (its
timeline says "<Station> job put back in the queue"), and the runners continue from the last
artifact. A forgotten drive lapses by itself four hours after your last work on the item, the
claim with it.

## Never

- Drive, approve or answer for an item the person did not ask this session to work on.
- Answer an open decision a runner's station asked (`thrumctl decide`): that is the person's
  act in the apps or their own terminal.
- Claim without driving: on a board with runners, the claim loses the race.
- Work on a station you do not hold: claim it first, so the board shows it at work.
- Post an artifact for work you did not do here: one artifact per job, about this run.
