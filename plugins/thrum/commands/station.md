---
description: Run any thrum station (plan, spec, review, verify, …) for an item in this session and answer the board
argument-hint: <item key> <station>, e.g. AC-2 plan
---

Run thrum's station for **$ARGUMENTS** (an item key, then a station name) here, in this
session. Use the `thrum` skill. For `build`, follow `/build` instead. For `check`, `review` and
`verify`, run `thrumctl run <key> <station> --here` in the background and show its result: they
run in a fresh session, as a runner runs them. The steps below are for the others, and
for a person who asks to do one of those by hand.

1. `thrumctl claim <key> <station>`; read the `prompt.md` it names and every file in its
   `attachments/`.
2. Do the station's task as the brief says. Plan, spec, review, release and close only read
   code and write; they change no repository.
3. Write the body with the sections the brief names for your verdict, and answer with
   `thrumctl submit <dir> --verdict … --summary … --body-file …`.
   - **A spec whose work needs more than one pull request** (one per repository, or two
     reviewable steps in one) splits the item: write the parts to a JSON file and add
     `--parts-file <file>`. Each part is `{"title": …, "repository": "<a repository of the
     item's project>", "tasks": "<its - [ ] lines>", "after": [{"part": <n>, "wait":
     "stack" | "merged"}], "thinking": {"model": …, "effort": …}}`; at least two parts.
     `stack` (the default) builds on the earlier part (in its repository on its branch, as a
     stack; in another at once); `merged` waits for its merge, only for what git cannot carry
     (a package published on merge, a migration that must run on stage first; say why in the
     tasks). `thinking` (optional) is that part's build. Approving the spec files the parts
     as rows of the item, `AC-11.1`, `AC-11.2`.
   - **A choice only staff can make**: ask it as decisions, never only in prose: a JSON
     file of `[{"id": "short-kebab-case", "question", "why", "options": [{"label", "effect",
     "recommended": true}], "other": true}]` and `--decisions-file <file>`. With
     `--verdict needs_human` the item waits for the answers and the station runs again with
     them; a passing plan or spec may carry them too, answered before it is approved. Ask as
     few as you can; the brief's "Decisions made", the lessons and the repository's rules
     settle many.
   - **A review** lists its findings with a severity each (blocking, major, minor, nit) in a
     JSON file, `--findings-file <file>`, and in its `## Findings`; a blocking or major one
     makes it `fail`. Post them on the pull request as one `COMMENT` review only once the
     person agreed (the `thrum` skill, "Reviews and the fix loop").
   - **A triage that finds a duplicate** of a related item asks the reporter by its title
     first, then answers with `--duplicate-of <KEY>`: `--verdict fail` for an open item (or a
     won't do the reporter accepts), `--verdict needs_human` for one closed as done or a
     ruling they dispute (the `thrum` skill, "Duplicates").
   - **A verify** reaches each screen as the brief's "The app's feature map" says, walks a flow
     there that fits, and adds `--feature-map-file <file>` with the screens and actions it used
     and the flow it walked (the `thrum` skill, "The feature map").
     It saves each screenshot in the claim folder's `out/` (the brief's "Files to attach"),
     named by its step's number and what it shows; `submit` attaches them. Never post them in
     the conversation.
   - **The thinking chain**: on a pass, set the next station's model and effort with
     `--next-model <haiku|sonnet|opus> --next-effort <low|medium|high|xhigh|max>` (or
     `--next-file`), from what you now know of the work. The workflow step caps it; staff
     may override it.
4. Show the person the summary, and what they decide next (`/approve`, `/sendback`).
