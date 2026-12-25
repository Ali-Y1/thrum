---
id: create-note
title: Create a note
area: Notes
screens: [notes, note-editor]
---

# Create a note

A user saves a titled note from the browser or the terminal, can cancel an unfinished draft
without saving it, and finds the saved note again from the note list.

## Sub-features

- `create-open-toolbar` opens a blank editor from the `New note` button.
- `create-open-keyboard` opens a blank editor with the `n` key.
- `create-save` saves a title and a body.
- `create-cancel` discards an unfinished draft.
- `create-cli` creates a note from the terminal.

## How to get to it (user POV)

- The `New note` button in the browser toolbar.
- The `n` key in the browser, with focus outside an editable field.
- `notes create --title <title> --body <body>` in a terminal.

## Driving it

Preconditions:

- Notes is healthy on the chosen target and `verify-notes doctor` passed.
- No note is titled `VERIFY <run id> Release checklist` or `VERIFY <run id> CLI note`.

- **Open from the toolbar.** Choose `New note`. Handle: `verify-notes browser click --role button --name "New note"`. Expect: a form named `Note editor`, focus in the `Title` textbox.
- **Enter content.** Type a title and a body. Handle: `verify-notes browser fill --role textbox --name "Title" --value "VERIFY <run id> Release checklist"`, then the same for `Body` with `Tag and publish`. Expect: `Save note` becomes enabled.
- **Save.** Choose `Save note`. Handle: `verify-notes browser click --role button --name "Save note"`. Expect: a status `Note saved`, and the heading reads the title typed.
- **Open from the keyboard.** Focus the note list and press `n`. Handle: `verify-notes browser press --key "n"`. Expect: the same empty `Note editor` form; no `n` was typed anywhere.
- **Cancel a draft.** Type `VERIFY <run id> Discard me` as the title and choose `Cancel`. Handle: button `Cancel`. Expect: the note list returns with no `Discard me` link.
- **Create from the terminal.** Create a second note with the CLI. Handle: `verify-notes cli -- notes create --title "VERIFY <run id> CLI note" --body "From the terminal" --format json`. Expect: exit code `0`; stdout holds the new note's ID and title.

## Proof

- End state: the note list shows `VERIFY <run id> Release checklist` and `VERIFY <run id> CLI note`, and no `Discard me`.
- Second view (read-only): each note read back where it was not written. The browser's note: `verify-notes cli -- notes show <id> --format json`. The terminal's note: open it from `All notes` in the browser. Title and body match what was typed.
- Side effects: two notes more in the data directory (local) or the account (shared); nothing else changed.
- Files: `create-note/create-save.aria.txt`, `create-note/create-save.png`, `create-note/create-cli.json` under the run's evidence folder.

## Gotchas

- Pressing `n` while a textbox has focus types the letter instead of opening an editor.
- Titles are trimmed on save: compare the rendered title, not the draft input.
- `Note saved` alone is no proof; read the note back from the second view.
- Delete both `VERIFY` notes in cleanup; keep their proof files.
