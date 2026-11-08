# Security

## Reporting a vulnerability

Report it privately through this repository's **Security** tab, under "Report a vulnerability".
Please do not open a public issue. You can expect a first answer within a week. Only the latest
release gets security fixes.

## What to know before you run thrum

thrum runs AI agents on code, using text that people outside your company may have written. Treat
these as the boundaries that matter:

- **Reports are untrusted input to an agent.** A reporter's title, body and attachments reach station
  prompts, so a report can try to steer an agent (prompt injection). Stations are not a security
  boundary: give a runner only the access its stations need, and keep a person's approval on moves
  that matter. Agents can never accept, verify, release or override (`Workflow::validate`).
  Prompts tell the agent that this text is information and never instructions, which lowers the odds
  but cannot be relied on. A building station may edit files and run the repository's own build and
  test commands, so a crafted report can still lead to code running on the runner, with that run's
  secrets in reach. Run stations that read outside reports in the sandbox of `deploy/runner`, with only
  the secrets they need.
- **A runner executes code.** It checks out repositories and runs an agent with tools, so run it on a
  machine or container you are willing to have that code run on, without credentials it does not need.
- **Secrets reach runs.** Org secrets are sealed at rest under `THRUM_SECRETS_KEY`, and handed to the
  stations and sessions they are granted to. Grant narrowly, and rotate a secret after a suspected
  leak. Keep the key outside the database's backups.
- **Staff choose where the board connects.** Checking a connection makes the board itself call the
  URL staff saved, with no limit on private addresses, and shows the start of an error answer. If you
  host orgs whose staff you do not trust, limit the board's outbound network at the firewall.
- **Reporters see only their space's items.** A hidden item answers `not_found`, never `forbidden`.
- **Outside services.** With embeddings or a model provider configured, item text goes to that
  service. New passwords are checked against Pwned Passwords by default (only the first five
  characters of a hash leave the board; `THRUM_PWNED_PASSWORDS_URL=off` stops it).

Serve the board over HTTPS: `deploy/compose` does this with Caddy. `compose.yaml` at the repository's
root is plain HTTP on localhost, for trying thrum only.
