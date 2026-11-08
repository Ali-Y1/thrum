---
description: Group thrum items under an epic (a goal over items of one project), or show and close one
argument-hint: [<epic key> | new "<title>" | add <epic> <key>… | remove <epic> <key> | close <epic> | reopen <epic> | space <epic> <space|internal> | columns <epic>…|--all | group <epic>…|--all]
allowed-tools: Bash(thrumctl board:*), Bash(thrumctl show:*), Bash(thrumctl epic:*), Bash(thrumctl space:*)
---

Help the person work with thrum epics. Use the `thrum` skill. Staff make
and change epics; an epic in a space is read by that space's reporters and testers.

1. With an epic key, run `thrumctl show <epic>` and show its state, its progress, its goal and
   its members with what they wait for and what runs on them. With nothing, run
   `thrumctl board` and show its epic cards.
2. `new "<title>"`: ask for the goal (the scope, and what "done" means) when they gave none,
   write it to a file, and run `thrumctl epic new "<title>" --body-file <file>` (with
   `--project <slug>` when the org has several, `--org <key>` when they belong to several, and
   `--space <name>` when its space's reporters should see it).
3. `add <epic> <key>…`: run `thrumctl epic add <epic> <key>…`. When the board refuses one,
   say each reason it gave. An item already in another epic moves only with a reason they
   give: `--reason "…"`.
4. `remove <epic> <key>`, `close <epic>`: ask for the reason when they gave none, then run
   `thrumctl epic remove <epic> <key> --reason "…"` or `thrumctl epic close <epic> --reason
   "…"`. `reopen <epic>` runs `thrumctl epic reopen <epic>`.
5. `space <epic> <space|internal>`: run `thrumctl space <epic> <space> [--reason "…"]`. The
   board refuses a space while members are in another one, and names them: say which.
6. `columns <epic>…` or `group <epic>…` (or `--all`, every epic of the org they read, with
   `--org <key>` when they belong to several): run `thrumctl epic columns …` or
   `thrumctl epic group …` and say what the board stored for each. It changes only the
   person's own board: in the columns, an epic's members stand in their columns
   tagged with it; grouped, they are rows of its card. Anyone who reads the epic may. When the
   board refuses, say each key it named.
7. Never run a station on an epic: its members carry the work, each with its own plan, spec and
   build. Order them with `thrumctl block`, which the person decides.
