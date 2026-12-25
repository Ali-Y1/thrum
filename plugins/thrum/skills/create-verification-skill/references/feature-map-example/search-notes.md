---
id: search-notes
title: Search notes
area: Notes
screens: [notes, search-dialog, note-editor]
---

# Search notes

A user finds notes by title or body text, opens a match, tells "no matches" apart from a search
that did not run, and clears the search to get back to recent notes. Searching changes no data.

## Sub-features

- `search-open-toolbar` opens search from the `Search` button.
- `search-open-keyboard` opens search with the `/` key.
- `search-match` returns title and body matches.
- `search-open-result` opens a match in the editor.
- `search-empty` shows a complete empty state for a query with no match.
- `search-clear` clears the query and brings back recent notes.
- `search-cli` returns the same matches in the terminal.

## How to get to it (user POV)

- The `Search` button in the browser toolbar.
- The `/` key in the browser, with focus outside an editable field.
- `notes search <query>` in a terminal.

## Driving it

Preconditions:

- Notes is healthy on the chosen target and `verify-notes doctor` passed.
- A note titled `Quarterly plan` with body `Draft budget` exists (seeded locally; on a shared
  target, create it as `VERIFY <run id> Quarterly plan` first).

- **Open from the toolbar.** Choose `Search`. Handle: `verify-notes browser click --role button --name "Search"`. Expect: a dialog named `Search notes`, focus in its searchbox.
- **Open from the keyboard.** Close the dialog, focus the page and press `/`. Handle: `verify-notes browser press --key "/"`. Expect: the same dialog; no slash typed into the page.
- **Match a title.** Type `quarterly`. Handle: `verify-notes browser fill --role searchbox --name "Search notes" --value "quarterly"`. Expect: the `Search results` list holds `Quarterly plan` and not `Grocery list`.
- **Match a body.** Replace the query with `budget`. Handle: searchbox `Search notes`. Expect: `Quarterly plan` stays, with a body excerpt.
- **Open a result.** Choose `Quarterly plan`. Handle: `verify-notes browser click --role link --name "Quarterly plan"`. Expect: the dialog closes; the editor heading reads `Quarterly plan`.
- **No match.** Reopen search and type `volcano`. Handle: searchbox `Search notes`. Expect: a status `No matching notes` once the search finished.
- **Clear.** Choose `Clear search`. Handle: `verify-notes browser click --role button --name "Clear search"`. Expect: an empty searchbox, and `Recent notes` in place of the results.
- **Search from the terminal.** Search with the CLI for a match, then for `volcano`. Handle: `verify-notes cli -- notes search "quarterly" --format json`. Expect: exit code `0` both times; stdout is one object titled `Quarterly plan`, then `[]`.

## Proof

- End state: the results for `quarterly` show `Quarterly plan` only; `volcano` shows `No matching notes`.
- Files: `search-notes/search-match.aria.txt` and `search-notes/search-match.png` with the app's name, the query and the match; `search-notes/search-cli.json` with both terminal answers.

## Gotchas

- `/` typed while the editor or the searchbox has focus inserts text instead of opening search.
- Results update after a short debounce: wait for the list or the empty status, never a fixed sleep.
- Archived notes are left out unless `Include archived` is on.
- The CLI prints prose by default; use `--format json` for stable checks.
- Opening a result leaves the dialog: reopen search before the next query.
