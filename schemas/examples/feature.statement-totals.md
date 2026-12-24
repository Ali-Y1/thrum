---
id: statement-totals
title: Read a party's statement
area: Reports
screens: [reports-statement]
---

# Read a party's statement

A user opens a party's statement for a period and reads its opening, movement and closing totals.

## Sub-features

- `totals-in-box` shows each total inside its box at any width.
- `export-pdf` exports the statement as a PDF with the same totals.

## How to get to it (user POV)

- Reports › Statement.
- A party's page › `Statement` button.

## Driving it

Preconditions:

- Signed in to the test company with a party that has entries this month.

- **Open the statement.** Choose Reports › Statement. Handle: route `/reports/statement`. Expect: a heading `Statement`.
- **Show a party.** Pick the party and choose `Show`. Handle: button `Show`. Expect: three totals, each inside its box.

## Proof

- End state: the three totals sit inside their boxes at 1280 and 375 px.
- Side effects: None.

## Gotchas

- The report opens on this month; pick the period first.
