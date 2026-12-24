---
name: maintain-verification-skill
description: "Periodic pass that keeps a project's verify skill (.claude/skills/verify-<app>/) and its feature files (.thrum/features/, feature/v1) honest: one read-only source reader per feature, one live session that drives every feature, a check against the thrum board's feature map, and at most one draft pull request of proven corrections. Never edits product code. Use for /thrum:maintain-verification-skill, \"audit the verify skill\" or \"are the feature files still right\"."
disable-model-invocation: true
---

# Maintain a verification skill

Adapted from Cursor's pstack `maintain-verification-skill` (github.com/cursor/plugins,
`harness/pstack`, MIT License: `../pstack-LICENSE`), for Claude Code and thrum: the feature map is the repository's
`.thrum/features/` in the `feature/v1` format, the board's own feature map is a second source for
what is missing, and the outcome is at most one **draft** pull request.

A feature map rots the moment the app changes. This is the upkeep loop for a skill written by
`/thrum:create-verification-skill` (or any project-local verify skill whose features live in
`.thrum/features/`). The unit of rigour is the feature, not every sentence: cover every feature
file from source and drive every feature live, without turning every bullet into a command.

The format and the result values are in
[`../create-verification-skill/references/feature-format.md`](../create-verification-skill/references/feature-format.md).
Read it first.

## Outcomes

Pick one, and say which:

- **clean**: every feature got source and live coverage; nothing worth shipping. No branch, no
  pull request.
- **changed**: one draft pull request ships proven corrections to the feature files or the skill.
- **blocked**: coverage could not finish, or a proven fix could not ship safely. Say exactly what
  blocked it.

A product regression found on the way is reported in every outcome; it never makes one `clean`
silently and never goes into the pull request.

## Edit scope

Edit only `.claude/skills/verify-<app>/` (its `SKILL.md` and the helper scripts it owns) and
`.thrum/features/`. Never edit product code during a pass, nor its tests, configs or seeds. A
behaviour a feature file describes that the app no longer has is either doc drift (fix the file)
or a product regression (report it; do not paper over it in the file). Never weaken a step, an
`Expect:` or a `Proof` item to make a broken behaviour pass.

## Pass

0. **Locate the target.** Find the verify skill: a project-local skill under `.claude/skills/`
   whose body has Launch, Doctor and Drive sections and reads `.thrum/features/`. Several
   candidates: ask which. None, or no `.thrum/features/`: stop and point at
   `/thrum:create-verification-skill` instead of inventing a target. Work from the up-to-date
   default branch (`git fetch origin`), in a worktree when the repository's rules ask for one.

1. **Index and format hygiene.** Read `.thrum/features/README.md` and list its sibling files. Fix
   missing, extra, duplicate or dead entries. Check every file against the format: frontmatter
   keys (`id`, `title`, `area`, optional `screens`, nothing else), `id` equal to the file name, the
   H1 equal to `title`, the five H2s in order, `Preconditions:` first in `Driving it`, `Expect:` on
   every step, a `Second view` where steps change data, unique sub-feature IDs. When the project
   is on a thrum board, the problems the board found in the default branch's files are shown to
   staff there; fix every one it names. Lightweight: no generated inventory.

2. **Source wave.** One read-only subagent per feature file, launched in one message so they run
   at once: `Agent` with `subagent_type: "Explore"` and `effort: "lower"`. The brief names the
   feature file and the repository, says "read only: do not edit files, do not start or drive the
   app", and asks "how does this user-facing feature work, from source?". Each returns: a feature
   summary / its source entry points (paths) / likely drift with citations, or none / one live
   recipe for the coordinator. Afterwards, `git status` shows that nothing changed.

3. **Reconcile.** Every feature file has a returned summary. Merge overlapping recipes into as few
   app states as practical. Spot-check the cited drift; do not re-prove clean claims. Then look for
   what is missing:
   - recent churn (`git log` since the files last changed) for user-facing surfaces no feature
     covers; call one missing only with a concrete source path;
   - on a thrum board, its feature map: `thrumctl map flows <ORG> <PROJECT>` and `thrumctl map
     show <ORG> <PROJECT>`. A flow or screen no feature file covers is a candidate (check it against
     the source before adding it); a slug in a file's `screens:` that the map no longer has is
     drift; an action the map marks as stale or changing data is a hint for that feature's steps
     and its `Second view`.

4. **Live pass.** Required even when the source looks clean. You, the coordinator, own all the
   driving; follow the verify skill's own launch model: one long-lived instance driven serially for
   servers and UIs, or a fresh isolated session per drive for short-lived CLIs (the skill's Launch
   decides, not this one). Drive the **local target** unless the person names the shared one; on a
   shared environment follow the skill's rules there: never launch, stop, reset or kill anything,
   its Doctor reads the deployed commit (waiting for deploy is no failure: stop and say so), and
   only the test data the project's context allows. Exercise every feature at least once, every
   entry point it lists, and record a result per sub-feature: `proved`, `failed`, `unreachable` or
   `not_run`. Hold three invariants the whole pass, whatever fails:
   1. Never drive an instance you have not health-checked since it last did something surprising:
      Doctor before the first drive, Doctor on each fresh session where sessions are the unit,
      Doctor again after any failed drive; where Doctor cannot see the failure (a wedged UI on a
      healthy process), reset to a known state or relaunch instead of hoping.
   2. Evidence captured so far survives every cleanup, checked at its named place, not assumed.
   3. Nothing a drive started outlives its usefulness: a failed iteration's residue is cleaned
      whether the session is stuck, exited or shared (on a shared environment, clean the residue,
      the test data this pass created, never the environment).

   A Doctor failure caused by drift in the skill is drift: fix it within the edit scope and retry
   once (restart what the fix invalidated, nothing more) before calling the pass `blocked`. A
   sub-feature is `unreachable` only with the concrete unmet precondition (sign-in, a role, an
   operating system, outside state) and the route tried; if the file omits that precondition,
   that is drift too. Any harness fix from triage is driven live again before it ships. The final
   teardown comes after the last drive of the pass, re-proofs included, so nothing outlives the
   pass; the evidence stays where the skill keeps it.

5. **Triage.** A wrong or missing user-POV description, step, handle or `Expect:` is doc drift: fix
   the file. Working behaviour the harness cannot drive is a harness gap: fix the skill or its
   helper (scripts executable, invocation in the skill body). App behaviour that is actually broken
   is a product gap: record it with the sub-feature, the step, what it showed and the evidence
   path, and keep it out of the pull request. On a thrum board, offer to file it (`/thrum:new` a
   bug, with the evidence attached) and file only on the person's yes.

6. **Ship or stop.**
   - **changed**: re-read every changed file, then check the diff touches nothing outside the edit
     scope (`git diff --name-only` lists only `.claude/skills/verify-<app>/…` and
     `.thrum/features/…`). One branch, made as the repository's instructions say, without upstream
     tracking. Commit as its convention says, push with an explicit refspec, and open **one draft**
     pull request (`gh pr create --draft`): the drift fixed and the proof for each fix, the
     per-sub-feature results of the live pass, the product gaps found (reported, not fixed). Never
     merge it and never mark it ready; the repository's people review it with the code. Once it is
     merged, `thrumctl features refresh ORG PROJECT` makes the board read the new files.
   - **clean** or **blocked**: no branch, no pull request. Report the outcome and the coverage
     honestly.

Keep short run notes (features covered, results per sub-feature, unmet preconditions, confirmed
drift, product gaps, outcome) in a scratch location outside the repository; never commit them.
