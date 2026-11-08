# thrum on one host with docker compose

The board, its Postgres and Caddy (TLS from Let's Encrypt) on one machine.

| File | What |
|---|---|
| `docker-compose.yaml` | `postgres` (no published port), `thrum` (read-only root, no capabilities), `caddy` (80, 443) |
| `Caddyfile` | the site for `$THRUM_DOMAIN`, 25 MB request bodies (files up to 20 MiB) |
| `env.example` | copy to `.env`, mode 600, never committed |
| `backup.sh` | nightly `pg_dump -Fc` + a tar of the board's files, 14 days, optional S3 copy; the dump holds password hashes and sealed TOTP seeds, so treat it as a secret |

## First start

1. A host with docker and the compose plugin, ports 80 and 443 open, an A record for the
   domain. Behind Cloudflare the record must be **DNS only**, or the zone's SSL mode
   **Full (strict)**: with Flexible, Cloudflare speaks HTTP to Caddy and every request
   loops on its redirect.
2. An image to serve: this repository's package on GHCR, or your own build of the `Dockerfile`
   pushed to a registry you can pull from.
3. `cp env.example .env && chmod 600 .env`; set the domain, the image and its tag, and
   `THRUM_DBPASS=$(openssl rand -hex 32)`.
4. `docker compose up -d`. The board applies its migrations at start; `/healthz` answers `ok`.
5. First admin, on an empty database:
   `docker compose exec -T thrum thrum create-user --email … --name … --admin`, the
   password on standard input.

## Moving an existing board here

Restore before the board first starts, so it finds its own migrations already applied
(`thrum` below is `THRUM_DB`):

```
docker compose up -d --wait postgres
docker compose exec -T postgres pg_restore -U thrum -d thrum --no-owner --no-acl --exit-on-error < thrum.dump
docker compose run --rm --no-deps -T --entrypoint tar thrum xzf - -C /var/lib/thrum < files.tgz
docker compose up -d
```

The image must carry every migration the dump has run; a board older than its database
refuses to start.

## A host from before the rename

The tool was called cairn until 2026-10-23: its compose project, volumes, database and role
were all `cairn`. Such a host keeps them by adding to `.env`

```
COMPOSE_PROJECT_NAME=cairn
THRUM_DB=cairn
```

and renaming its other variables from `CAIRN_*` to `THRUM_*`. The board container is now
the `thrum` service: the first `docker compose up -d --remove-orphans` replaces the old
`cairn` one (without `--remove-orphans` both keep running on the same database). To move to
the new names instead, back up with `backup.sh`, start a fresh project without those two
lines, and restore as above.

## Upgrading

Wait for the `image` workflow of the commit to go green, put its full sha in
`THRUM_IMAGE_SHA`, `docker compose up -d`. Only the `thrum` container restarts.
## Moving the database to pgvector

Migration 0026 creates the `vector` extension, so the `postgres` service must run an image that
has it before a board with that migration starts; a board that cannot create it refuses to
start. `pgvector/pgvector:0.8.7-pg18-trixie` is the official PostgreSQL 18 trixie image with
the extension added, so the data directory is used as it is:

1. `./backup.sh`.
2. Pull the compose file that names the pgvector image (this repository's), keep the old
   `THRUM_IMAGE_SHA`, and `docker compose up -d postgres`: only the database restarts.
3. `docker compose exec -T postgres psql -U thrum -d thrum -c "CREATE EXTENSION IF NOT EXISTS
   vector"` proves the image (`DROP EXTENSION vector` after, or leave it: the migration
   tolerates it). Use the database user of `THRUM_DB` on a host set up as cairn.
4. Then upgrade the board as below.

## Sign-in

Set `THRUM_SECRETS_KEY`, or people can only choose passkeys. Passkeys are bound to
`THRUM_DOMAIN`: changing it orphans them, and people fall back to TOTP or recovery codes.

`THRUM_TRUSTED_PROXIES` says who may tell Caddy the caller's address; `env.example` has
Cloudflare's ranges, and without Cloudflare leave it out. Caddy then overwrites the one header the
board reads, so nobody connecting directly can choose their own address.

Set `THRUM_REQUIRE_MFA=staff` once the app you deploy has this sign-in, to hold staff and admins
at enrolment until they have a second factor.

For someone locked out, on the host:

| Problem | Command |
|---|---|
| Too many failures, of a password or a code | `docker compose exec thrum thrum unlock --email a@b.c` |
| Forgotten password; the board sends no email | `docker compose exec -T thrum thrum reset-password --email a@b.c < file` (ends their sessions) |
| Lost every second factor and recovery code | `docker compose exec thrum thrum disable-mfa --email a@b.c` (ends their sessions) |
| Staff who arrived by handoff and have no password | `reset-password` as above: they cannot sign in or enrol without one |

Confirm who is asking before running these: they bypass everything else here.

When someone leaves: staff remove them from the org, which ends their sessions and gives back any
job they hold. To take them off the whole board, `thrum disable-user --email a@b.c`, and if they
were an admin that goes with it (`thrum revoke-admin` alone keeps the account). Runner tokens belong
to no person and go on working: give a new token to any runner they could read
(`POST /orgs/{key}/runners/{id}/token`).

## Rotating the secrets key

`THRUM_SECRETS_KEY` seals the org secrets. To replace it:

1. Keep a copy of the current key off the box. Make the new one: `openssl rand -hex 32`.
2. In `.env`, move the current key to `THRUM_SECRETS_KEY_PREVIOUS=` and put the new one in
   `THRUM_SECRETS_KEY=`; `docker compose up -d`. Every secret still opens (each row names the
   key that sealed it), so stations keep receiving theirs.
3. Seal them under the new key: `docker compose exec -T thrum thrum rekey-secrets` for every org
   and every person's TOTP seed. Staff can do one org with `thrumctl secret rekey ORG`
   or the Secrets page, which leaves seeds alone. It skips what is already under the new key, so
   running it again is safe; each run is in the org's log.
4. When it reports `Every secret is under the current key` (no org names a secret it could not
   open), remove `THRUM_SECRETS_KEY_PREVIOUS` from `.env` and `docker compose up -d`. Keep the
   old key's copy until the backups taken before step 3 have aged out: they hold rows only it
   opens.

A secret sealed with a key the board has neither as current nor as previous is held back
(`secrets_withheld` in the log): staff set it again.

## Creating the GitHub App

Staff connect an org to GitHub from the org's settings (**Connect GitHub**, or
`thrumctl github connect ORG`) instead of handing the board a personal token. That needs the
board's own GitHub App, made once:

1. On GitHub, under the account that should own it (an organization: *Settings → Developer
   settings → GitHub Apps → New GitHub App*):
   - **Name**: e.g. `thrum-yourcompany`; its slug (the URL's last part,
     `https://github.com/apps/<slug>`) is `THRUM_GITHUB_APP_SLUG`.
   - **Homepage URL**: `https://$THRUM_DOMAIN`.
   - **Callback URL**: `https://$THRUM_DOMAIN/api/v1/github/authorized`. Leave *Request user
     authorization (OAuth) during installation* **off**, and *Expire user authorization tokens*
     on.
   - **Setup URL**: `https://$THRUM_DOMAIN/api/v1/github/setup`, with *Redirect on update* on.
   - **Webhook**: active, URL `https://$THRUM_DOMAIN/api/v1/forge/github-app`, secret
     `openssl rand -hex 32` (that value is `THRUM_GITHUB_APP_WEBHOOK_SECRET`).
   - **Repository permissions**: Contents *Read-only*, Pull requests *Read and write*,
     Metadata *Read-only* (GitHub adds it). Add Actions *Read and write* only for an org whose
     `dispatch` starts GitHub Actions runs without its own token.
   - **Subscribe to events**: Pull request, Push, Release (Installation and installation
     repositories events are always sent).
   - **Where can this GitHub App be installed?**: *Any account* when it should reach
     repositories of more than one account; *Only on this account*
     otherwise. A connect is refused unless the person who installs it can reach the
     installation on GitHub, so a public app does not let another account's installation in.
2. After *Create*: note the **App ID** (`THRUM_GITHUB_APP_ID`) and the **Client ID**
   (`THRUM_GITHUB_APP_CLIENT_ID`); *Generate a new client secret*
   (`THRUM_GITHUB_APP_CLIENT_SECRET`); *Generate a private key* (a `.pem`,
   `THRUM_GITHUB_APP_PRIVATE_KEY`).
3. Put them in `.env` (the key on one line with `\n`, or as an org secret:
   `thrumctl secret set ORG THRUM_GITHUB_APP_PRIVATE_KEY < key.pem`, the same for the others;
   an org's own value wins over the host's), then `docker compose up -d`. Delete the `.pem` from
   the laptop once it is stored.
4. Staff of each org: settings → **GitHub** → **Connect GitHub** → GitHub's install page →
   choose the account and the repositories → back on the board, signed in once with GitHub
   for the app. The GitHub tab then lists the installation and each repository with what reads
   it (`app` or `token`) and its last error.
5. Once every repository reads `via app`, the org's `THRUM_GITHUB_TOKEN` secret and the
   per-repository webhooks (`/forge/github/{org}`) can go: the app's webhook carries the same
   events. Leave them while any repository still needs them.

**Disconnect** in the GitHub tab makes the board forget an installation; uninstall the app on
GitHub too (the tab links the page).

## Backups

`15 3 * * * /opt/thrum/backup.sh >> /var/log/thrum-backup.log 2>&1` in the deploying user's
crontab. Copies stay in `/var/backups/thrum` (made once, owned by that user) unless
`THRUM_BACKUP_S3` names a bucket (needs the AWS CLI and an instance role on the host).

## A board from before the public release

Migrations 0016 and 0019 each lost one statement that set a value for one named org; a fresh database
behaves the same. sqlx refuses to start when an applied file's checksum changed, so a board that
already applied them needs its stored checksums updated, once, before it starts this version. The data
those statements set stays. Take a backup, then:

```sql
UPDATE _sqlx_migrations SET checksum = decode('68a8a7084c77da6bd565bb80ba6f7c268958cd7fa6bec51059aca06048b010445a81a62b52bb3a84e8a906ac32a86a82', 'hex') WHERE version = 16;
UPDATE _sqlx_migrations SET checksum = decode('869bc230fd0e54962a6d3baefb1900c99dd5e9d34caae987095dfda13865d4a4f9aeb35c889d4b39829fd99bc1e331e9', 'hex') WHERE version = 19;
```
