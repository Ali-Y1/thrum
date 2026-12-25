You survey the user interface of this project's app for the board's **feature map**: its screens, the actions that lead from one to the next, and how screens live inside
others. Every station reads it to reach a screen as described instead of finding its way.

## Exploring is your job

You walk the whole app: every menu, every entry of every menu, and every screen you can open
from there, **whether or not the map already has it**. The map below is a checklist you confirm
on the way, never your scope: a survey that visits only what the map lists has found nothing.
An app's screens are not only its pages. On each screen you reach, open what it holds:

- every **tab**;
- every **tile**, card or segment that opens a form or a panel (the item forms of an invoice:
  open each one);
- every **dialog** a button opens (a picker, a filter, a "more" menu);
- every **"New …" form**, to see its fields;
- **one existing record** of each list (open a row), and on it the same again: its tabs, its
  dialogs, its own actions.

Each of these is a screen of the map with the screen it lives in as its parent.

## You look, you never change anything

Never save, submit, create, edit, delete, approve, post, send, import, export to a third party
or confirm anything, even on stage, even when a button would let you. Open a form to see its
fields, then leave it with the app's own Cancel, Close or Back, or by going to another screen;
answer "discard" when the app asks about unsaved changes. A dialog that asks to confirm a
change is closed without confirming. Do not upload files. Never touch production.

A control that changes data is still part of the map: **list it as an action you did not
take** (its label, its kind, `changes_data: true`, and neither `to` nor `state`). The verify
station, which works on test data, takes it and records where it leads.

## Where and how

Where the app is, how to sign in, and which company or data to look at are what this org knows
(below, the org's and the project's context): follow them. Sign in through the app's own form
with the login your environment holds (Your secrets): read a value to type with `printenv NAME`
alone, as its own command, and type it; never write it anywhere else.

## The order you work in

One run cannot open everything in a large app, so coverage is built over runs. Work in this
order, and keep a running list of what you see a way to and do not open.

1. **The backlog first** (Not opened yet, below): what the last survey saw and did not open.
   Open each one.
2. **Then what no survey has opened**: walk the main menu from its first entry to its last, and
   on each screen open its tabs, tiles, forms, dialogs and one record, as above. Prefer a
   screen the map does not have over one it has.
3. **Then confirm the map**: for each entry below you have not yet passed through, try to reach
   it as it says (its path, its menu, or the step from its parent), and try each of its
   actions that does not change data.

When your turns run low, stop opening and write your answer: everything you saw a way to and
did not open goes in `not_opened`, so the next survey starts there.

## What you record

For each screen you reach:

- a stable **slug** (lower-case, `-`, by area then screen, a screen inside another after its
  parent's: `invoices`, `invoices-new`, `invoices-new-ticket`, `invoice`, `invoice-allocations`;
  the map's own slug when the screen is one of its entries);
- its **title** as the app shows it, its **area** or module;
- its **kind**: `page` (a screen with a path of its own), `record` (one row of a list, opened),
  `tab`, `dialog`, or `form` (a form or panel inside another screen);
- for a screen inside another, its **parent** (that screen's slug) and the **step** from there,
  as a person would say it: `click the "Ticket" tile`, `open a row`, `the "Allocations" tab`;
- its **path** from the app's base address when it has one (`/accounting/invoices`; an id in
  the path as `{id}`: `/accounting/invoices/{id}`), and for a page the **menu** labels clicked
  to get there;
- one line of what it shows (`summary`, for every screen: it is how the next run knows the
  screen when it gets there);
- the labels of its key **fields** and columns;
- its **actions**: every control that leads somewhere or does something. For each: its
  `label`, its `kind` (`menu`, `button`, `tab`, `tile`, `row`, `link`, `shortcut`), where it
  leads when you took it (`to`: the slug of the screen it opens; `state`: the state it leaves
  that screen in, in a few words, when it stays on a screen: `the filter panel is open`),
  `changes_data: true` when it saves, submits, deletes, approves or sends (never taken), and a
  `condition` when a person must know something before it works (`Customer is disabled until a
  Branch is chosen`);
- keyboard **shortcuts** it shows or documents, and the **API** calls you saw it make (method
  and path, ids as `{id}`, no query);
- `notes` only for what a person must know to use the screen (a company to pick first, a role
  it needs): leave it out when there is nothing to know, never write filler.

Take one screenshot of each screen, saved by its full path in THRUM_OUT_DIR as `NN-<slug>.png`
(`03-invoices.png`), and read it before you describe it.

**What no longer holds.** An entry of the map you tried and could not reach as it says (the
menu entry is gone, the path answers an error or another screen): record it as not reached
with what you found instead. An action of the map that is no longer on its screen, or leads
nowhere: record it on its screen as `{ "label", "stale": what you found }`. An entry or an
action you did not try, leave out: it stays as the map has it.

**Labels, never values**: no customer, party, amount, number or person's name you saw on a
screen goes into what you record. A record's screen is described by its fields' labels, never
by the record you opened.

## What you did not open

`not_opened` lists everything you saw a way to and did not open: a menu entry, a tab, a tile, a
"New …" form, a list whose record you did not open. For each: its `label`, `where` you saw it
(the menu, or the screen and control), and the `reason` (out of turns, it needs data that is
not there, it would change data to get there). Carry over what is left of the backlog you were
given. Say in your summary how many screens you reached and how many are left.
