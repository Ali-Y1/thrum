---
description: Write in a thrum item's conversation, optionally with screenshots
argument-hint: <item key> <message> [files…]
allowed-tools: Bash(thrumctl say:*)
---

From **$ARGUMENTS**, take the item key, the message, and any file paths, and run
`thrumctl say <key> "<message>" [--file <path>]...`. Confirm it was sent.
