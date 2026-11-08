---
description: Send a thrum station's output back with what should change; it runs again
argument-hint: <item key> <station> <what should change>
allowed-tools: Bash(thrumctl sendback:*)
---

From **$ARGUMENTS**, take the item key, the station (plan, spec, build, …) and the rest as
the feedback, and run `thrumctl sendback <key> <station> "<feedback>"`. Confirm what was sent
back.
