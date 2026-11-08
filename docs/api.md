# thrum HTTP API (v1)

Base path `/api/v1`. JSON in and out (`Content-Type: application/json`), except file
uploads and downloads. Times are RFC 3339 in UTC. Money is integer micro-dollars
(`*_usd_micros`, 1 USD = 1 000 000). States, actor kinds, station kinds and verdicts use the
snake_case names of `schemas/workflow.v1.json` and `schemas/artifact.v1.json`.

## Errors

Every error is

```json
{ "error": "not_found", "message": "item SB-12 not found", "details": [] }
```

| Status | `error` |
|---|---|
| 400 | `bad_request` — malformed JSON or parameters |
| 401 | `unauthenticated` — no or bad token |
| 403 | `forbidden` — signed in, not allowed; `factor_required`, `enrol_required` — see Authentication |
| 404 | `not_found` (also for items the caller may not see) |
| 409 | `conflict` — e.g. a station already runs, a key or email already exists |
| 422 | `invalid` — refused by a rule; `details` lists each problem as a sentence |
| 429 | `too_many_attempts` — wait `Retry-After` seconds; without that header, an administrator must act |

## Authentication

People send `Authorization: Bearer <session token>`, or a browser holds the session in a cookie
(below). Runners send their runner token to `/runner/lease`, and the job token they get back to
every `/runner/jobs/{id}/…` call. 

| Method | Path | Body | Returns |
|---|---|---|---|
| POST | `/auth/login` | `{ "email", "password", "cookie"? }` | `{ "token", "user": User }`, or `{ "user" }` with `"cookie": true`, or `MfaNeeded` on an account with a second factor. 401 is the same for a wrong password and an unknown address; 429 `too_many_attempts` with `Retry-After` while the address waits, known or not |
| POST | `/auth/mfa` | `{ "ticket", "code" }` (TOTP or recovery code) or `{ "ticket", "passkey": PublicKeyCredential }` | as `/auth/login` |
| POST | `/auth/mfa/passkey` | `{ "ticket" }` | `{ "options": RequestChallengeResponse }`, for `navigator.credentials.get`; 409 when the account has no passkey or the board has no `THRUM_PUBLIC_URL` |
| POST | `/auth/exchange` | `{ "code", "cookie"? }` — the one-time code a product handoff returned | as `/auth/login`, never `MfaNeeded`: only accounts with nothing else can have a code |
| POST | `/auth/logout` | — | 204; the session ends and its cookie is cleared |
| POST | `/auth/device` | `{ "name"? }` (at most 60 characters; `thrumctl` when empty) | `DeviceGrant`. 429 while the address holds five open grants |
| POST | `/auth/device/token` | `{ "device_code" }` | `{ "token", "user": User }` once approved, once; 400 `authorization_pending` until then, 400 `slow_down` when asked within the interval, 403 `access_denied` once denied, 401 for a grant that expired, was collected, or ended with its person's sessions |
| GET | `/auth/device/{code}` | — | `DeviceRequest`; the code as typed, any case, with or without the dash. 404 for one that expired or was decided |
| POST | `/auth/device/{code}/approve` | `Confirm` | 204: the terminal gets a device session on its next ask. Takes the password, and `code` as `Confirm` does |
| POST | `/auth/device/{code}/deny` | — | 204: the terminal is told so |
| GET | `/me` | — | `{ "user": User, "memberships": [Membership] }` |
| POST | `/me/password` | `{ "current_password", "new_password", "code"? }` | `{ "token"? }`: every other session ends, and this one gets a new token, in the answer for a bearer caller or in the cookie. Replace what you hold. The new password is judged first, so a refused one spends no code. 403 `forbidden` on a wrong password, 403 `factor_required` when a code is needed, 409 for an account with no password, 422 lists each problem with the new one |
| GET | `/me/sessions` | — | `[Session]`, newest first |
| DELETE | `/me/sessions` | — | 204: every session but this one ends |
| DELETE | `/me/sessions/{id}` | — | 204; 404 for one that is not the caller's |
| GET | `/me/auth-events` | — | `[AuthEvent]`, the latest 50 |
| GET | `/me/mfa` | — | `MfaStatus` |
| POST | `/me/mfa/totp` | `Confirm` | `{ "secret", "uri", "qr": [string] }`: a seed to add to an authenticator, base32; `uri` is `otpauth://`; `qr` is the QR code of `uri`, one string of `0` and `1` per row, to draw locally. 409 when the account has TOTP, or the board has no `THRUM_SECRETS_KEY` |
| POST | `/me/mfa/totp/confirm` | `{ "code" }` | `{ "recovery_codes": [string] \| null, "token"? }`: TOTP is on, every other session ends and this one gets a new token. Codes come with the first factor, shown once. 422 on a wrong code; a seed waits 15 minutes |
| POST | `/me/mfa/totp/remove` | `Confirm` | 204; every other session ends |
| POST | `/me/mfa/recovery-codes` | `Confirm` | `{ "recovery_codes": [string], "token"? }`: ten new ones, shown once; the old ones stop, every other session ends and this one gets a new token |
| POST | `/me/mfa/passkeys/options` | `Confirm` | `{ "options": CreationChallengeResponse }`, for `navigator.credentials.create`; 409 without `THRUM_PUBLIC_URL` |
| POST | `/me/mfa/passkeys` | `{ "name", "credential": RegisterPublicKeyCredential }` | `{ "id", "name", "recovery_codes": [string] \| null, "token"? }`; every other session ends and this one gets a new token; 422 when the browser's answer is refused |
| POST | `/me/mfa/passkeys/{id}/remove` | `Confirm` | 204; every other session ends |
| PUT | `/me/epic-board` | `{ "in_columns": { "<epic key>": bool } }`, 1–200 keys | `{ "in_columns": { "<epic key>": bool } }` — the caller's own board choice per epic |

```
User        { "id": uuid, "email": string, "name": string, "is_admin": bool }
MfaNeeded   { "mfa_required": true, "ticket": string,
              "methods": ["passkey" | "totp" | "recovery_code"] }   // five minutes, once
Confirm     { "password": string, "code"?: string }
Session     { "id": uuid, "created_at", "last_seen_at", "expires_at", "ip": string | null,
              "user_agent": string | null, "current": bool,
              "kind": "sign_in" | "device", "name": string | null }   // name: a device's
DeviceGrant { "device_code": string,   // only the terminal holds it
              "user_code": string,     // "BCDF-GHJK", for the person to compare
              "verification_uri": string | null,            // the app's /#/device, with THRUM_PUBLIC_URL
              "verification_uri_complete": string | null,   // the same, ?code=BCDFGHJK
              "expires_in": 600, "interval": 5 }            // seconds
DeviceRequest { "user_code": string, "name": string, "ip": string | null,
                "user_agent": string | null, "created_at", "expires_at" }
AuthEvent   { "kind": "signed_in" | "sign_in_failed" | "signed_out" | "password_changed"
                      | "session_ended" | "sessions_ended" | "factor_failed" | "totp_enabled"
                      | "totp_removed" | "passkey_added" | "passkey_removed"
                      | "recovery_code_used" | "recovery_codes_renewed" | "membership_ended"
                      | "password_reset" | "factors_reset" | "account_disabled" | "admin_revoked"
                      | "device_approved" | "device_denied",
              "ip": string | null, "user_agent": string | null, "at" }
MfaStatus   { "has_password": bool,   // false: arrived by handoff; nothing here can be changed
              "totp": bool, "passkeys": [{ "id", "name", "created_at", "last_used_at" }],
              "recovery_codes": int,   // how many are left
              "totp_available": bool, "passkeys_available": bool }
Membership  { "org": string (key), "role": "reporter" | "tester" | "staff",
              "space": Space | null }
Space       { "id": uuid, "name": string, "external_id": string | null }
```

`GET /me` also answers `"must_enrol_mfa": bool`: with `THRUM_REQUIRE_MFA=staff`, staff and admins
without a second factor get 403 `enrol_required` from everything but `/me…` and `GET /orgs` until
they set one up.

A password has 15 to 256 characters, and is refused when it is common, a repeated pattern, the
account's own address or name, or in a known breach.

Changing what protects an account (`Confirm`, `/me/password`) takes the password, and on an account
with a second factor, 403 `factor_required` until `code` is sent, unless this session proved a
factor in the last 15 minutes. `code` is a TOTP code or a recovery code, which it spends; proving
one counts as a factor for those 15 minutes. Wrong
passwords and codes count towards the same waits as signing in, 429 included. A chat turn's token
gets 403 from all of it.

A session lasts 24 hours and ends after an hour unused (`THRUM_SESSION_MAX_HOURS`,
`THRUM_SESSION_IDLE_MINUTES`). Use means a person is there: a request with `wait`, `/orgs/{key}/changes`,
and anything sent with `X-Thrum-Idle: 1`, which an app adds when nobody has touched it for a minute,
do not count. A session that ended is 401.

**A terminal** signs in with a device grant (after RFC 8628): it asks `/auth/device`,
shows the person `user_code` and the app's `/#/device` page, and asks `/auth/device/token` every
`interval` seconds. The person, signed in to the app, approves it there with `Confirm`. The token it
gets is a **device session**: it ends 14 days unused and 90 days after approval
(`THRUM_DEVICE_IDLE_DAYS`, `THRUM_DEVICE_MAX_DAYS`), and it answers 403 `device_cannot` to
`/me/password`, `/me/sessions…`, `/me/auth-events`, `/me/mfa…`, `/auth/device/{code}…`, and to
`POST` on `/orgs/{key}/members`, `/orgs/{key}/runners`, `/orgs/{key}/runners/{id}/token`,
`/orgs/{key}/webhook-secret/…`, `/orgs/{key}/handoff-secret/…` and `/orgs/{key}/github/connect`.
Everything else it does as its person. What ends a person's sessions ends it too, and an approved
grant not yet collected with it.

**In a browser**, on the board's own origin, send `"cookie": true` when signing in: the session
comes back as the `__Host-thrum_session` cookie (`thrum_session`, without `Secure`, only when
`THRUM_PUBLIC_URL` is `http://`), `HttpOnly`, `SameSite=Strict`, and never in the body. Every
request but `GET` and `HEAD` made with that cookie, and a sign-in that asks for one, must send
`X-Thrum-CSRF: 1` with an `Origin` that is the board's, else 403. An `Authorization` header wins
over a cookie and needs neither.

An admin acts as staff in every org. Staff see every item of their org; reporters and
testers see only their own space's items, never an internal one.

An **org** is one board: its key prefixes every item (`TT-12`), and it holds the members,
runners, workflow, stations, lessons, cap and secrets. A **project** is a product inside it
with one or more repositories; every item belongs to one. A **space** is an outside company
that reports into the org (earlier versions called it a client); an item filed
by staff without one is *internal*.

## Orgs

| Method | Path | Who | Body | Returns |
|---|---|---|---|---|
| GET | `/orgs` | any | — | `[Org]` the caller belongs to (all, for an admin) |
| POST | `/orgs` | admin | `{ "key", "name", "monthly_cap_usd_micros"?, "workflow"? }` | `{ "org": Org, "webhook_secret", "handoff_secret" }` — the secrets are shown once; the webhook's can be rotated later (`/orgs/{key}/webhook-secret/rotate`) |
| GET | `/orgs/{key}` | member | — | `OrgDetail` |
| PATCH | `/orgs/{key}` | staff | `{ "name"?, "triage_idle_seconds"?: int \| null }` | `Org`. `name` renames it (not blank). `triage_idle_seconds`: how long the triage conversation waits for a person's next message before the item waits in Needs info, 60 to 86 400; `null` returns to the board's default, the host's `THRUM_CHAT_IDLE_SECONDS` (600 unless set); an absent field is unchanged. 422 lists every problem and changes nothing |
| PUT | `/orgs/{key}/workflow` | staff | a `workflow/v2` document | `OrgDetail`; 422 lists every workflow error |
| GET | `/orgs/{key}/changes` | member | query `seen` (the count last seen), `wait` (seconds, at most 30) | `{ "version": int }`: the org's change count, at once when `seen` is absent or older, else when the next change arrives (an item moved, a station queued, started or finished, a message). A board reads its cards again whenever it moves |
| GET | `/workflows/standard` | any | — | the standard `workflow/v2` (`Workflow::standard()`), to reset an org to it |
| POST | `/orgs/{key}/files?name=…&media_type=…` | member | the raw bytes (≤ 20 MB) | `FileRef { "name", "media_type", "sha256", "bytes" }`. Pictures (png, jpeg, gif, webp), PDF and plain text only (422 otherwise). A message or a new item then names it; only its uploader may |
| GET, POST | `/orgs/{key}/spaces` | staff | `{ "name", "external_id"? }` | `[Space]` / `Space` |
| DELETE | `/orgs/{key}/spaces/{id}` | staff | — | 204; its items become internal. 409 while a member belongs to it |
| GET | `/orgs/{key}/projects` | member | — | `[Project]`, by name |
| POST | `/orgs/{key}/projects` | staff | `{ "slug", "name" }` | `Project`. The slug is lowercase kebab-case, at most 40 characters, unique in the org (409) |
| PATCH | `/orgs/{key}/projects/{slug}` | staff | `{ "name"?, "slug"?, "ship_on_verify"?, "auto_fix"?, "auto_fix_max_rounds"? }` | `Project`. A new slug keeps the project's items and repositories; 409 when another project has it. `ship_on_verify`: a passing verification moves the project's items from Test to Ship; off unless set. `auto_fix`: a failing review sends the item back to Build by itself, at most `auto_fix_max_rounds` times (1 to 10, default 3; 422 outside) before staff take over ("The review's fix loop"); off unless set |
| DELETE | `/orgs/{key}/projects/{slug}` | staff | — | 204. 409 while it holds items or repositories, or when it is the org's last project |
| GET, POST | `/orgs/{key}/projects/{slug}/repositories` | staff | `{ "name", "url", "github_full_name"? }` | `[Repository]` / `Repository`. A repository's name is unique in the org (409) |
| PATCH | `/orgs/{key}/repositories/{id}` | staff | `{ "project" }` (a slug) | `Repository`, moved to that project. 409 while an open item of its current project has a part that names it |
| GET, POST | `/orgs/{key}/members` | staff | `{ "email", "name"?, "password"?, "role", "space_id"? }` | `[Member]` / `Member`. A new email creates the user (`name` and a `password` the standard accepts required then). Making an existing person staff ends their sessions, and is 409 for someone with no password. Reporters and testers need a space; staff have none. `client_id`, the old name, is 422 |
| DELETE | `/orgs/{key}/members/{user_id}` | staff | — | 204: they leave the org, every session of theirs ends and any job they hold there is queued again; what they wrote stays. 409 for the org's last staff member |
| GET, POST | `/orgs/{key}/runners` | staff | `{ "name", "kind": "device" \| "github", "labels": [string] }` | `[Runner]` / `{ "runner": Runner, "token" }` — the token is shown once |
| PATCH | `/orgs/{key}/runners/{id}` | staff | `{ "paused"?: bool, "labels"?: [string] }` | `Runner`; `labels` replaces them (`push` lets it take the build) |
| POST | `/orgs/{key}/runners/{id}/token` | staff | — | `{ "runner": Runner, "token" }` — a new token, shown once; the old one stops working at once, jobs the runner holds may finish |
| DELETE | `/orgs/{key}/runners/{id}` | staff | — | 204. The runner's token stops working; every job it holds is a lost lease: queued again, or expired after its last attempt |
| GET | `/orgs/{key}/insights` | staff | query `days` (1–365, default 30), `space_id`, `project` (a slug) | `Insights`: delivery and how the board is doing |
| POST | `/orgs/{key}/history/sync` | staff | — | `{ "repositories": int (read), "failed": [{ "repository": "owner/name", "error" }], "without_credentials": ["owner/name"] }`: read the repositories' pull requests and commits from GitHub now; the board also reads them every ten minutes. Each repository is read on its own, with the org's GitHub App installation on its owner, else `THRUM_GITHUB_TOKEN` ("GitHub"); one GitHub refuses is recorded as that repository's error and the others are still read. A pull request linked to an item or a part that changed since the last read moves it as the webhook would ("Parts"). 409 when no repository has either |
| GET | `/orgs/{key}/github` | staff | — | `GitHub`: the board's GitHub App, the org's installations, and how each repository is read |
| POST | `/orgs/{key}/github/connect` | staff | — | `{ "url", "expires_at" }`: the app's install page on GitHub with a signed `state` naming the org and the caller, good for 15 minutes. 409 when the board has no GitHub App (or a setting is wrong; the message names each) or no `THRUM_PUBLIC_URL` |
| DELETE | `/orgs/{key}/github/installations/{installation_id}` | staff | — | `{ "installation_id", "account_login", "uninstall_url", "message" }`: the board forgets the installation and its tokens; the app stays installed on GitHub until someone uninstalls it at `uninstall_url`. 404 when the org has no such installation |
| GET | `/orgs/{key}/stations` | staff | — | `[StationView]`, in life-cycle order |
| GET | `/orgs/{key}/stations/{station}` | staff | — | `StationView` + `{ "builtin", "versions": [{ "version": int, "body": string \| null, "created_at", "created_by" }], "lessons": [Lesson] }` |
| PUT | `/orgs/{key}/stations/{station}` | staff | `{ "body": string \| null }` | the station, as above. Saves a new version of its definition; `null` returns to the built-in one. 422 when blank or over 20 000 characters, and, for a text with Agent Skills frontmatter, listing every way it does not fit the station (name, tools beyond what it is granted, unknown inputs, output other than a passing artifact's sections, a decisions claim the board does not honour). The agent never reads the frontmatter |
| GET | `/orgs/{key}/lessons` | staff | query `station`, `status` | `[Lesson]`, newest first |
| POST | `/orgs/{key}/lessons` | staff | `{ "station", "text" }` | `Lesson`, active at once. 409 when the station already follows 30 |
| PATCH | `/orgs/{key}/lessons/{id}` | staff | `{ "status": "active" \| "rejected" \| "retired", "text"? }` | `Lesson`. Proposed → active (with an edited text) or rejected; active → retired; retired or rejected → active. 409 at 30 active |
| GET | `/orgs/{key}/decisions` | staff | query `status`: `open` (the default), `answered` or `dropped` | `[Decision + { "item": { "key", "title", "state" } }]`, newest first (answered ones by when they were answered), at most 200: what the org's stations asked staff to choose |
| GET | `/orgs/{key}/sort` | staff | — | `Sort`: the org's sort file, "Sort" |
| PUT | `/orgs/{key}/sort` | staff | a sort file, or `null` | `Sort`. Saves a new version; `null` removes the file and the org is no longer sorted. 422 lists every problem of the file at once. Every open proposal becomes `stale` |
| POST | `/orgs/{key}/sort/tune` | staff | `{}` | 202 `{ "started": true }`: a tuning run of the sort file starts in the background ("Sort tuning") and ends as a `sort_tuned` org event, and as a proposal when its draft scores higher. 409 without a sort file, when the file says `"tuning": false`, or while a run of the org is going |
| GET | `/orgs/{key}/sort/proposals` | staff | — | `[SortProposal]`, newest first, at most 50 |
| GET | `/orgs/{key}/context` | staff | — | `ContextView`: the org's root context and each project's, and how many proposals wait |
| PUT | `/orgs/{key}/context` | staff | `{ "body": string \| null }` | `ContextDoc`: the org's next version; `null` or an empty body clears it. 422 beyond 8,000 characters. Open proposals become `stale` |
| PUT | `/orgs/{key}/projects/{slug}/context` | staff | `{ "body": string \| null }` | `ContextDoc`: the project's next version, as above (proposals stay) |
| POST | `/orgs/{key}/context/propose` | staff | `{}` | 202 `{ "started": true }`: the board drafts a proposal in the background, ending as a `context_proposed` org event and, when it drafted one, a proposal. 409 while one is being drafted |
| GET | `/orgs/{key}/context/proposals` | staff | — | `[ContextProposal]`, newest first, at most 50 |
| PATCH | `/orgs/{key}/context/proposals/{id}` | staff | `{ "status": "accepted" \| "rejected", "note"?, "body"?: string }` | `ContextProposal`. Accepting saves the draft, or `body` (staff's edit), as the org's next version; `edited` says it differed. 409 for one not `proposed` (a `stale` one: the context changed since). 422 for a `body` with `rejected` |
| GET | `/orgs/{key}/embeddings` | staff | — | `Embeddings`: whether the board embeds items, the model and similarity floor, how many of the org's items hold a current vector, and the failure while its calls fail ("Related items by meaning") |
| POST | `/orgs/{key}/related/marks` | staff | `{ "marks": [{ "item": key, "related": key, "verdict": "related" \| "not_related" }] }`, at most 5,000 | `{ "imported": int, "unknown": [key] }`: the marks kept as `import` marks of the pairs ("Marks"), an earlier import of a pair replaced; a key of no item of the org is skipped and listed |
| GET | `/orgs/{key}/related/eval` | staff | query `floor` (comma-separated similarities, at most 10; the org's floor when left out) | `RelatedEval`: the words search and the search as built at each floor (identifiers first), scored on the org's marks; each score names its `floor` and `identifiers_first`. 422 lists every refused floor |
| GET | `/orgs/{key}/related/tuning` | staff | — | `RelatedTuningView`: `embeddings` (on or off), `setting { min_similarity, identifiers_first, tuned }` (the org's, or the board's while `tuned` is false), `default_min_similarity`, `tunings` (newest first, at most 20: `RelatedTuning`) |
| POST | `/orgs/{key}/related/tune` | staff | `{}` | 202 `{ "tuning_id" }`: a run judges, scores and proposes in the background and ends as a `related_tuned` org event. 409 while one runs, or with embeddings off |
| PATCH | `/orgs/{key}/related/tunings/{id}` | staff | `{ "status": "accepted" \| "rejected" }` | `RelatedTuning`. Accepting makes its floor and identifier rule the org's setting. 409 for a run that is not `proposed`, and for one proposed against another setting than the current one (it becomes `stale`). 422 for another status |
| PATCH | `/orgs/{key}/sort/proposals/{id}` | staff | `{ "status": "accepted" \| "rejected", "note"?, "file"?: SortFile }` | `SortProposal`. Accepting saves the draft, or `file` (staff's edit, validated like any sort file: 422 lists every problem), as the org's next sort file version, created by the caller; `edited` says the file differed from the draft. 409 for a proposal that is not `proposed`, and for a `stale` one (the sort file changed since it was drafted). `file` with `rejected` is 422 |
| PUT | `/orgs/{key}/dispatch` | staff | `{ "repo": "owner/name", "workflow": "thrum-station.yml", "ref": "main", "token_env": "THRUM_GITHUB_TOKEN" }` or `null` | the same: queued jobs labelled `github` start that workflow with input `job_id`; the token is the org secret named `token_env`, else that variable on the board's host (a `CAIRN_*` name reads its `THRUM_*` twin when it is unset, and the other way round) |
| GET | `/orgs/{key}/secrets` | staff | — | `[Secret]`, by name: never a value. 409 without `THRUM_SECRETS_KEY` on the board's host |
| PUT | `/orgs/{key}/secrets/{name}` | staff | query `project` (a slug: that project's secret, else the org's); `{ "value"?, "stations": [station kind], "sessions"?: bool, "connections"?: bool }` | `Secret`. With `value`: set it, or rotate it when it exists; without: change who receives it and keep the value (422 for a new one). `connections`: a connection may name it as `${NAME}`; left out, an existing secret keeps its mark and a new one has none. 422 lists every problem: the name (an environment variable, capitals, digits and `_`, at most 64; not `PATH`, `HOME`, `LD_*` …), neither stations nor `connections` for a station secret, stations, sessions or connections for a board's own one (`THRUM_…`), an empty value, one over 16 KiB or holding NUL. 409 without the key |
| DELETE | `/orgs/{key}/secrets/{name}` | staff | query `project` | 204; 404 when there is none. 409 without the key |
| POST | `/orgs/{key}/secrets/rekey` | staff | — | `{ "rekeyed": [name], "skipped": int, "unreadable": [name] }` (a name is `NAME` or `project/NAME`): every secret not under the board's current key sealed again under it, in one transaction, after the host got a new `THRUM_SECRETS_KEY` with the old one as `THRUM_SECRETS_KEY_PREVIOUS`; those already under it are skipped, those under a key the board does not have are named and left. 409 without the key |
| GET | `/orgs/{key}/events` | staff | query `kind`, `before` (an id) | `[OrgEvent]`, newest first, 100 at a time: `secret_set`, `secret_rotated`, `secret_scoped`, `secret_deleted`, `secrets_delivered`, `secrets_withheld`, `secrets_rekeyed`, `webhook_secret_revealed`, `webhook_secret_rotated`, `handoff_secret_revealed`, `handoff_secret_rotated`, `sort_tuned` (`{ "outcome": "proposed" \| "no_better" \| "failed", "proposal_id", "base_version", "cost_usd_micros", "examples", "replayed", "cause"?, "problems"?, "scores"?, "regressions", "corrected_fixes", "confirmed_regressions" }`), `embeddings_failed` (`{ "cause" }`, when the org's embedding calls start failing), `embeddings_recovered` (`{}`, when one works again), `context_proposed` (`{ "outcome": "proposed" \| "failed", "proposal_id"?, "cost_usd_micros"?, "read"?, "cause"? }`), `related_tuned` (`{ "outcome": "proposed" \| "no_better" \| "failed", "tuning_id", "cost_usd_micros", "min_similarity"?, "identifiers_first"?, "f1"?, "cause"? }`), `routine_saved` (`{ "routine", "enabled", "connections" }`), `routine_deleted` (`{ "routine" }`), `connection_saved` (`{ "connection", "enabled", "secrets" }`), `connection_deleted` (`{ "connection" }`), `connections_delivered` (`{ "to": { "runner" }, "for": { "station" \| "chat" \| "routine" }, "connections", "secrets" }`). Names only, never a value |
| POST | `/orgs/{key}/webhook-secret/rotate` | staff | — | `{ "webhook_secret" }`, new and shown this once; GitHub's webhooks need it before they deliver again |
| POST | `/orgs/{key}/webhook-secret/reveal` | staff | — | `{ "webhook_secret" }`, once, for an org whose secret was never shown (one created by an earlier version); 409 once it was shown (at creation, here, or by a rotation): rotate it instead |
| POST | `/orgs/{key}/handoff-secret/rotate` | staff | — | `{ "handoff_secret" }`, new and shown this once; the product that signs its reports (`/handoff/{key}/reports`) needs it before they are accepted again |
| POST | `/orgs/{key}/handoff-secret/reveal` | staff | — | `{ "handoff_secret" }`, once, as the webhook secret's; 409 once it was shown |

```
Org       { "key", "name", "role": "reporter" | "tester" | "staff",
                "monthly_cap_usd_micros": int (0 = no cap),
                "spent_this_month_usd_micros": int | null (staff only) }
OrgDetail Org + { "workflow": workflow/v2,
                  "triage_idle_seconds": int | null (the org's own; null: the board's default),
                  "triage_idle_default_seconds": int (the board's default: THRUM_CHAT_IDLE_SECONDS) }
Member        { "user": User, "role", "space": Space | null }
Project       { "slug", "name", "ship_on_verify": bool, "auto_fix": bool, "auto_fix_max_rounds": int,
                "repositories": [Repository] }
Repository    { "id", "name", "url", "github_full_name": string | null, "project": slug }
Runner        { "id", "name", "kind", "labels": [string], "paused": bool,
                "last_seen_at": time | null }
Secret        { "name", "project": slug | null (every project), "stations": [station kind],
                "sessions": bool, "connections": bool (a connection may name it),
                "board_own": bool (a CAIRN_… name, never delivered),
                "key_matches": bool (sealed with the board's current key),
                "opens": bool (current or previous key; false: held back until set again),
                "set_by": string | null, "set_at": time, "created_at": time }
OrgEvent      { "id", "kind", "actor_kind": "staff" | "system", "actor": string | null,
                "data": object (names, job, item, station, to; never a value), "created_at" }
GitHub        { "app": { "configured": bool, "slug": string | null, "problems": [string] },
                "token": bool (THRUM_GITHUB_TOKEN held, as an org secret or on the host),
                "installations": [Installation],
                "repositories": [{ "id", "name", "project": slug, "github_full_name",
                                   "via": "app" | "token" | null, "synced_at": time | null,
                                   "error": string | null, "error_at": time | null }],
                "warning": string | null (neither an installation nor a token) }
Sort          { "version": int | null (none saved yet), "file": SortFile | null (none: never sorted),
                "created_at": time | null, "created_by": string | null,
                "key": bool (THRUM_OPENROUTER_KEY held, as an org secret or on the host; never the value),
                "open_proposals": int (proposals waiting for staff, the sort needs them) }
Embeddings    { "on": bool, "model": string | null, "min_similarity": float,
                "items": int (not epics, not parts), "embedded": int (a vector of the current model and text),
                "paused_until": time | null, "failing": { "since": time, "cause" } | null }
RelatedEval   { "judged_items": int, "related_pairs": int, "not_related_pairs": int,
                "scores": [{ "search": "words" | "meaning", "floor": float | null,
                             "given": int, "judged_given": int, "right": int,
                             "right_among_given": float | null,   // right / judged_given
                             "related_pairs": int, "found_share": float | null,   // right / related_pairs
                             "none_related": int, "left_empty": int }] }
ContextDoc    { "version": int | null, "body": string | null, "created_at": time | null, "created_by": string | null }
ContextView   { "org": ContextDoc, "projects": [{ "slug", "name", "context": ContextDoc }], "open_proposals": int }
ContextProposal { "id", "status": "proposed" | "accepted" | "rejected" | "stale", "base_version": int,
                "body", "reasons": [{ "change", "reason" }], "cost_usd_micros": int, "created_at",
                "decided_by": string | null, "decided_at": time | null, "note": string | null,
                "edited": bool, "accepted_version": int | null }
SortProposal  { "id", "status": "proposed" | "accepted" | "rejected" | "stale",
                "base_version": int, "base": SortFile | null (the file it was drafted from), "draft": SortFile,
                "scores": [{ "question": "label:<group>" | "priority" | "complexity" | "all" (last),
                             "examples": int,
                             "current" | "draft": { "agree": int, "auto_set": int, "auto_set_agree": int } }],
                "regressions": [{ "item", "question", "source", "truth", "draft": string | null }],
                "reasons": [{ "change", "reason" }], "examples": int, "cost_usd_micros": int,
                "created_at": time, "decided_by": string | null, "decided_at": time | null,
                "note": string | null, "edited": bool, "accepted_version": int | null }
Installation  { "installation_id": int, "account_login", "account_type": "Organization" | "User",
                "repository_selection": "all" | "selected", "repositories": ["owner/name"],
                "suspended_at": time | null, "connected_by": string | null,
                "connected_at": time, "uninstall_url" }
```

### GitHub

An org connects to GitHub by installing the board's GitHub App on a GitHub account (an
organization or a person); the board then calls GitHub for that account's repositories with
installation tokens: minted with a JWT the app's private key signs (RS256), valid an hour, kept
and minted again five minutes before they expire. The history sync, release matching, stack
retargeting and a dispatch whose `token_env` is not set use them; a repository whose owner has
no installation is read with `THRUM_GITHUB_TOKEN` as before. Staff see each repository's
credential (`via`) and its last error.

The app's settings are `THRUM_GITHUB_APP_ID`, `THRUM_GITHUB_APP_PRIVATE_KEY` (the PEM GitHub
hands out; a one-line value with `\n` reads too), `THRUM_GITHUB_APP_WEBHOOK_SECRET`,
`THRUM_GITHUB_APP_SLUG`, `THRUM_GITHUB_APP_CLIENT_ID` and `THRUM_GITHUB_APP_CLIENT_SECRET`, each
read from the org's board-own secret of that name first, then from the host; none is
ever logged or answered. `THRUM_PUBLIC_URL` must be set: GitHub sends people back to it.

Connecting, in the browser:

1. `POST /orgs/{key}/github/connect` → open `url` (GitHub's install page for the app).
2. GitHub sends the browser to the setup URL, `GET /api/v1/github/setup?installation_id=…&state=…`.
   The board checks `state` (signed with the org's webhook secret, not expired, its staff member
   still staff) and sends the browser on to GitHub's sign-in for the app.
3. GitHub sends it to the callback URL, `GET /api/v1/github/authorized?code=…&state=…`. The board
   keeps the installation only when the account that signed in can reach it on GitHub (an id in
   a URL proves nothing), and when no other org of the board connected it; an account's earlier
   installation for the org is replaced. Then it redirects to the app,
   `/#/settings/github?org=KEY&github=connected` (`github=failed` on the back link of a refusal); a refusal is a short page saying why.

Both callbacks answer pages, not JSON. Org events: `github_connected`, `github_disconnected`,
`github_installation_deleted`, `github_installation_suspend`, `github_installation_unsuspend`,
`github_installation_repositories_added`, `github_installation_repositories_removed`.

### Secrets

Values are sealed with AES-256-GCM under `THRUM_SECRETS_KEY` (64 hex digits) and never answered
back. A lease (`POST /runner/lease`) carries, as `env`, the secrets of the job's org or of its
item's project (a project's wins over the org's of that name, scope and all) that name the
job's station kind; a claim (`POST /items/{key}/claim`) carries only those also marked
`sessions`. They are not part of the job document. A row opens with the key its stored id names:
the current `THRUM_SECRETS_KEY` or, during a rotation, `THRUM_SECRETS_KEY_PREVIOUS` (rekey, above,
then remove the old key). The board reads `THRUM_GITHUB_TOKEN`,
`THRUM_GITHUB_WRITE_TOKEN` and a dispatch's `token_env` from the org's secret of that name
first, then from its host.

## Items

| Method | Path | Who | Body | Returns |
|---|---|---|---|---|
| GET | `/orgs/{key}/items` | member | query `state`, `space_id`, `project` (a slug), `epic`, `label`, `priority`, `kind`, `q`, `sort` (all optional) | `[ItemSummary]`, for staff most urgent first, then newest first; for reporters and testers newest first. `q`: words separated by spaces, each in the key, title or body (any case, `%` `_` `\` literal, at most 10). `label` (comma-separated) keeps the items carrying every one (any case), `priority` (comma-separated) those at any one, `kind` (comma-separated `bug`, `feature`, `task`, `epic`) those of any one. `sort`: `priority`, `newest`, `oldest`, `updated` or `key`. Every refused value is listed in one 422; `label`, `priority` and `sort=priority` are staff only (403). Items only, for staff too: a part is a row of its item (`parts`), never a card; `GET /items/SB-11.1` reads one. Staff's lists include epics, a reporter's or tester's their space's epics; a member is listed on its own too. `state` leaves epics out (they stand in no column). `epic` is staff only (403): `epic=SB-25` lists that epic's members (404 for no such item, 422 for an item that is not an epic); `epic=none` the items that are not epics and belong to no epic |
| GET | `/orgs/{key}/search` | member (a chat token too, as its owner) | query `q` (1–2,000 characters), `limit` (1–20, default 10) | `[{ "item": ItemSummary, "similarity": float \| null }]`, best first: the items the caller may see most like the text, ranked as a station's own search (`/runner/jobs/{id}/search`; "Related items by meaning"): those naming one of its identifiers (a key such as `SB-12`, a code such as `TI123456`, `api#351`) first, then by meaning (the text embedded by the board's model, at or above `THRUM_EMBEDDINGS_MIN_SIMILARITY`), else by its words when the board does not embed or the embedding call fails. `similarity` is `null` for an item found by an identifier or by words. Staff search every item of the org; a reporter or tester their own space's only, never an internal one, so a chat finds exactly what its owner may see. Items only, as in the list: no part (a row of its item), no epic, no item closed as a duplicate (its original stands for it). `item` is the list's `ItemSummary`, staff's fields empty for others. One embedding call per search, not counted in the org's spend (as a station's own search). Every refused value is listed in one 422 (`q` empty or longer than 2,000 characters, `limit` outside 1–20). By meaning at or above the question's floor and then by every word, as the org's chat file's `search` says (defaults when it has none, "Search by meaning") |
| POST | `/orgs/{key}/items` | anyone the workflow lets file | `{ "title", "body", "kind": "bug" \| "feature" \| "task" \| "epic", "project"?, "space_id"?, "context"?: {string: string}, "files"?: [FileRef], "priority"?: Priority, "labels"?: [string] }` | `Item`. `priority` and `labels` are staff only (403), recorded as their own timeline entries. `project` is a slug, required unless the org has exactly one project. A reporter or tester files for their own space; staff may name one, or none for an internal item. `client_id`, the old name, is 422, never read as none. `files` (uploaded first) open the conversation, before any station reads it. `kind: "epic"` is staff only (403) and takes `title`, `body` (the goal), `project` and optionally `space_id` (none: internal): `files` or `context` is 422, each listed, and a `space_id` that is no space of the org is 422. Filing an epic queues no station ("Epics") |
| GET | `/items/{item_key}` | who may see it | — | `Item` |
| POST | `/items/{item_key}/follow-ups` | who may see it, and whom the workflow lets file | `{ "title", "body"?, "context"?: {string: string}, "files"?: [FileRef] }` | `Item` (the follow-up). Reports a problem with an item in Ship or closed as done: a new `bug` that follows it up (`follows_up`), filed by the caller in the item's project and space, never a part or an epic. It joins the item's epic unless that is closed as won't do (a done epic reopens, `epic_added` and `epic_reopened` as for any member); `follow_up` goes on both timelines; the item's conversation gets `<follow-up key> reports a problem with this after release <tag>` (`since it shipped` before a release) and the follow-up's opens with `Follow-up of <key>: <title> (released in <tag>)`, with the `files`, both in the caller's name. Then intake runs as for any item. A hidden item is 404; every broken rule is a 422 listing them all ("Follow-ups") |
| PATCH | `/items/{item_key}` | staff | `{ "project" }` (a slug) | `Item`, moved with its parts to that project; the timeline says `project`. 422 for a part (it moves with its parent) or when a part's repository is not one of the project's; 409 while a station is queued or running on it or a part. A member of an epic leaves it (`epic_removed`, reason `moved to project <slug>`, on both timelines); an epic moves only while it has no members, else 409 |
| PUT | `/items/{item_key}/epic` | staff | `{ "epic": item key, "reason"? }` | `Item` (the member). Puts the item in that epic; in it already, nothing changes. Every broken membership rule is a 422 listing them all ("Epics"). An item in another epic moves only with a `reason`: `epic_removed` (with it) on the old epic and the item, then `epic_added`, in one transaction |
| PUT | `/items/{item_key}/duplicate-of` | staff | `{ "of": item key }` | `Item`. Rules the item a duplicate of `of`, as a triage's `fail` with `duplicate_of` does ("Duplicates"): an original that is itself a duplicate stands for its own original; open or closed as won't do, the item closes as won't do with the link; closed as done, the item follows it up as a possible regression and stays where it is. Every broken rule is a 422 listing them all: the item is an epic, a part, split into parts, or closed; it names itself; the original is an epic or a part. 422 when `of` is no item of the org. A reporter or tester who sees the item gets 403 |
| GET | `/items/{item_key}/related` | who may see it | — | `[Similar]`, best first, at most five: the items of its own space a station of this item gets ("Related items by meaning"), each with its similarity (`null` when found by words); staff also get their own `mark` of each pair. 404 for an item the caller cannot see |
| PUT | `/items/{item_key}/related/{other_key}` | staff | `{ "verdict": "related" \| "not_related" \| null }` | `[Similar]`. Staff's mark of the pair ("Marks"); `null` takes it back. 404 for an `other` the caller cannot see, 422 for the item itself or another org's |
| PUT | `/items/{item_key}/space` | staff | `{ "space_id": space id \| null, "reason"? }` | `Item`. Sets or clears the space of any item, an epic's included; `null` makes it internal. Its parts move with it. `space_id` is required (422 without it), and 422 when it is no space of the org; the same space again changes nothing. Every broken rule is a 422 listing them all ("Epics": a part follows its item; a member of an epic in a space moves only to that space or to internal; an epic moves only to a space all its members are in, or to internal). The timeline says `space`. A reporter or tester who sees the item gets 403 |
| PUT | `/items/{item_key}/priority` | staff | `{ "priority": Priority, "reason"? }` | `Item`. How soon it is worked on: the board lists it in that order and runners take its jobs in that order. The timeline says `priority` (`from`, `to`, `reason`); the same value changes nothing. 422 for a part (it runs at its parent's) or an unknown value |
| POST | `/items/{item_key}/labels` | staff | `{ "add"?: [string], "remove"?: [string] }` | `Item`. Adds and removes labels in one change: trimmed, lowercased, letters, digits, `-`, `_`, `:` and `.`, at most 40 characters and 20 per item; every refused label is listed in the 422. The timeline says `labels` (`added`, `removed`); no change records nothing |
| DELETE | `/items/{item_key}/epic` | staff | `{ "reason" }` | `Item` (the member), out of its epic. 422 without a reason, or when it belongs to no epic |
| POST | `/items/{item_key}/moves` | per workflow | `{ "to": State, "reason"? }` | `Item`. An epic takes `{ "to": "close", "reason" }` (won't do, by hand) or `{ "to": "open", "reason"? }` (reopen one closed as won't do), staff only; any other `to` is 422, and so is a column name that is not one. The move commits at once and the first station of the column entered starts. A move with `reason` in its `MoveView` needs one from a person (closing as won't do, failing a test, going back a column): 422 without it, and it becomes the feedback of that first station. A move whose `requires` are not met (approving a plan or a spec that has not passed) is 409, and so is approving a plan or a spec while a decision it asked is open: "answer the open decisions first" |
| POST | `/items/{item_key}/skip` | staff | `{ "station": StationKind, "reason" }` | `Item`. Skips a station that holds the item (its last run did not pass, or expired): the column's next station starts. 409 when it holds nothing |
| GET | `/items/{item_key}/messages` | who may see it | query `after` (a message id, default 0), `wait` (seconds, at most 30) | `{ "messages": [Message], "assistant": Assistant, "changed": bool, "updated_at" }`. With `wait`, the answer waits until something about the item changes (a message, an event, a job); `changed` then says the item should be read again |
| POST | `/items/{item_key}/messages` | who may see it | `{ "body"?, "files"?: [FileRef] }`: text (at most 8 000 characters), files (at most 10, each uploaded by the caller to the org), or both | `Message`. A reporter or tester writing while the chat waits for them (`waiting.kind` `reporter`) starts it again, and so does staff on an item they filed (they are its reporter); other staff leave a note. A part's conversation is its parent's |
| GET | `/items/{item_key}/messages/{id}/files/{n}` | who may see it | — | the `n`th file of message `id`: pictures inline, the rest as a download; always `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox` |
| POST | `/items/{item_key}/claim` | staff | `{ "station": StationKind }` | `{ "job": job/v3, "job_token", "lease_seconds": 14400, "env": { NAME: value } }`: the station's job taken into the caller's own session, the one that waits or a new one where staff may run it; answered with the runner endpoints and the job token. 409 while a runner works on it |
| POST | `/items/{item_key}/rerun` | staff | `{ "station": StationKind, "feedback"? }` | `Item`. *Send back*: runs a station of the item's column again, with `feedback` in its job. An open run of it is cancelled first, and so are the open runs of the column's stations before it (running the plan by hand makes the chat moot). 422 when the station does not run in the item's column |
| POST | `/items/{item_key}/sort` | staff | `{}` | `{ "artifact": artifact/v3 \| null }`. Sorts the item now ("Sort"): the run's artifact, `null` when nothing was left to ask (every mark the file covers set by a person). 409 when the org has no sort file; 422 for an epic or a part |
| POST | `/items/{item_key}/decisions/{id}/answer` | staff | `{ "choice"?: int, "other"?: string, "note"?: string, "lesson"?: bool }` | `Item`. Answers decision `id` of this item: exactly one of `choice` (an option's index, from 0) and `other` (a non-empty answer of one's own, only when the decision's `other` is true), else 422. 409 when the decision is not open; 404 when the item has no such decision. Answering the last open blocking decision of an artifact runs its station again at once, as a send back whose feedback lists that artifact's answers. `lesson: true` proposes a lesson for that station ("Decisions") |
| PUT | `/items/{item_key}/contract` | staff | `{ "directive", "context", "verification" }` | `Item` |
| PUT | `/items/{item_key}/thinking` | staff | `{ "station": StationKind, "model"?: string \| null, "effort"?: Effort \| null }` | `Item`. Staff choose what a station runs with on this item, not capped by its step. An absent field stays as it is, `null` clears it; a half staff did not set is the step's own. With both cleared, what an artifact asked applies again. The timeline says `thinking`. 422 when the station is not in the workflow or does not run on this item (build, check and review run on parts; the others on the item) |
| POST | `/items/{item_key}/parts` | staff | `{ "parts": [{ "title", "repository", "tasks", "after"?: [int \| { "part", "wait": "stack" \| "merged" }], "pull_request"?: url }] }` | `Item` (the parent). Splits an item by hand, or adds parts to one already split. The parts are keyed `SB-11.1`, `SB-11.2` on. A bare number in `after` waits for that part to be merged. At least two parts for a first split. A part naming a pull request the item links takes it over; its build does not run again. 422 for an item that is a part, that is not in Build, or a part that stacks on two parts of its repository |
| POST | `/items/{item_key}/blockers` | staff | `{ "blocker": item key, "until": "stack" \| "merged" \| "verified" \| "released" }` | `Item`. The item's build waits until the blocker gets there, or for `stack` until the blocker's build passed; a link already there takes the new kind. A queued build no one took is cancelled while the link holds it, and the build is queued once it no longer does. Two parts of one item stack or wait for `merged` only; a stack is between parts of one item, on at most one part of its repository. 422 for a cycle, an item and its own part, or another org |
| POST | `/items/{item_key}/unblock` | staff | `{ "blocker": item key, "reason" }` | `Item`. Drops the link, with the reason kept on the timeline; the build is queued when nothing else holds it |
| GET | `/artifacts/{id}` | who may see its item | — | the `artifact/v2` or `artifact/v3` document, as the run wrote it; a reporter or tester gets it without its `decisions` |
| GET | `/artifacts/{id}/files/{name}` | who may see its item | — | the file's bytes, with its media type |

```
State       "plan" | "spec" | "build" | "review" | "test" | "ship" | "close"   // the columns, in order
ItemSummary { "key": "SB-12", "title", "kind": "bug" | "feature" | "task" | "epic",
              "state": State | EpicState,               // an epic's own state, never a column
              "outcome": "done" | "wont_do" | null,     // how a closed item ended; null for an epic
              "waiting": Waiting | null,                // null while a station works on it
              "needs_you": bool,                        // it waits for the caller; false for an epic
              "jobs": [{ "station", "status": "queued" | "leased", "created_at",
                         "by": string | null, "claimed": bool }],  // the card shows it working; claimed: a person's session
              "project": { "slug", "name" },
              "space": Space | null,                    // null: internal
              "reporter": { "id", "name" } | null,
              "part_of": { "key", "title", "number", "repository", "tasks",
                           "stack": StackPlace | null,
                           "behind": bool,          // its lower part got commits since its last passing build
                           "base": string | null    // the branch it builds on, while that part is unmerged
                         } | null,
              "parts": [PartRow],       // staff only: the item's card shows its parts as rows
              "blocked_by": [{ "key", "title", "state", "until": Until, "reached": bool }],
              "blocked": bool,          // some link still holds its build
              "branch": string,         // its build's branch: "thrum/sb-12", "thrum/sb-12.1"; "cairn/…" when filed by an earlier version
              "decisions_open": int,    // its decisions not answered yet; 0 for reporters and testers
              "epic": { "key", "title" } | null,   // the epic it belongs to; null for a reporter or tester who cannot see it
              "progress": Progress | null,         // an epic's, derived from the members the caller sees; null for other items
              "in_columns": bool | null,           // an epic's: the caller's choice, its members in the board's columns (true until they choose); null for other items
              "priority": Priority | null,          // staff only; a part shows its parent's; null for reporters and testers
              "labels": [string],                  // staff only, sorted; empty for reporters and testers
              "created_at", "updated_at" }
Priority    "urgent" | "high" | "normal" | "low"
EpicState   "open" | "done" | "wont_do"
Progress    { "total", "closed_done", "closed_wont_do",
              "by_state": { "plan", "spec", "build", "review", "test", "ship" },  // open members per column
              "held",                   // open members a station holds (needs_human, fail or error), or one of their parts
              "working",                // open members with a queued or leased job, on them or a part
              "needs_you" }             // open members whose Member.needs_you is true for the caller
PartRow     { "key": "SB-12.1", "title", "number", "repository", "state", "outcome",
              "after": [item key],      // the siblings it waits for: the graph
              "waits": [{ "key", "until": "stack" | "merged", "reached": bool }],   // the same edges, how
              "blocked": bool, "working": bool,
              "jobs": [{ "station", "status", "created_at", "by", "claimed" }],    // what runs on it
              "stack": StackPlace | null,  // its place in its repository's stack: [api 1/2]
              "branch": string, "base": string | null, "behind": bool,
              "pull_request": { "kind", "url", "title" } | null }
StackPlace  { "index": int, "size": int }  // from 1, among the parent's parts in that repository
Until       "stack" | "merged" | "verified" | "released"
Waiting     ( { "kind": "reporter" }                     // the chat asked; the reporter's answer runs it again
            | { "kind": "held", "station", "verdict" }   // run it again, send it back, or skip it
            | { "kind": "blocked" }                      // a link holds its build
            | { "kind": "approval", "station" }          // the plan or spec passed: staff approve
            | { "kind": "tester" } )                     // in Test: a tester passes or fails it
            + { "on": "reporter" | "staff" | "tester" | null }   // who must act: reporter,
                                                       // staff (held, approval), tester; null for blocked
Item        ItemSummary + {
              "body", "contract": { "directive", "context", "verification" } | null,
              "context": {string: string},
              "links": [{ "kind", "url", "title": string | null }],
              "moves": [{ "to": State | "open",               // what the caller may ask for now; an epic's: close or open
                          "requires": [StationKind], "ready": bool,
                          "reason": bool }],                  // the caller must say why
              "stations": [{ "station", "artifact_id", "verdict", "summary", "at",
                             "approved": bool }],      // the latest artifact of each, in life-cycle order
              "jobs": [{ "station", "status": "queued" | "leased", "created_at" }],
              "approved": { StationKind: artifact id },   // what staff approved on the way
              "reruns": [StationKind],                  // what the caller may send back now
              "column_stations": [StationKind],         // the column's stations, in the order they run
              "thinking": [Thinking],                   // staff only; empty for others
              "decisions": [Decision],                  // staff only, empty for others: open first, then the others newest first
              "timeline": [Entry],                      // a reporter's or tester's has no decision_* and no space entries, and only some epic_* ones ("Epics")
              "members": [Member],                      // an epic's, in board order, those the caller sees; empty for other items
              "follows_up": FollowUp | null,            // the shipped item it follows up; null when none, or the caller cannot see it
              "follow_ups": [FollowUp],                 // the follow-ups filed from it that the caller sees, oldest first
              "can_follow_up": bool,                    // the caller may POST /items/{key}/follow-ups: an item (not a part or an epic) in Ship or closed as done, and the workflow lets them file
              "duplicate_of": DuplicateOf | null,       // the item it was closed as a duplicate of; null when none
              "duplicates": [AlsoReported] }            // its duplicates the caller sees, oldest first: who also reported it
Similar     { "key", "title", "state": State, "outcome": "done" | "wont_do" | null,
              "similarity": float | null,               // cosine of the two vectors; null when found by words
              "mark"?: "related" | "not_related" }      // staff only: their own mark of the pair
DuplicateOf { "key": string | null, "title": string | null,   // null when the caller cannot see the original (another space, or internal)
              "state": State, "outcome": "done" | "wont_do" | null, "released_version": string | null }
AlsoReported { "key", "title", "reporter": string | null,     // the duplicate's reporter's name
              "space": string | null,                   // its space's name; null for an internal one
              "at": time }                              // when it was ruled a duplicate
FollowUp    { "key", "title", "state": State, "outcome": "done" | "wont_do" | null,
              "released_version": string | null }   // the release that closed it, by tag
Member      { "key", "title", "kind", "state": State, "outcome",
              "waiting": Waiting | null,                // as the member's own ItemSummary says
              "needs_you": bool,                        // it, or an open part of it, waits for the caller and nothing works on it
              "waits": [{ "key", "until": Until, "reached": bool }],   // every link that holds its build
              "blocked": bool, "working": bool,         // working: a job on it or on one of its parts
              "jobs": [{ "station", "status", "created_at", "by", "claimed" }],
              "parts": int }                            // how many parts it is split into
Thinking    { "station": StationKind,                 // each station that runs on this item, in chain order
              "model": string | null, "effort": Effort | null,   // what its next run gets
              "chosen_by": "step" | "artifact" | "sort" | "staff",
              "capped": bool,                         // an artifact or the sort asked above the step
              "ask": { "model"?, "effort"? } | null, "artifact_id": uuid | null,   // what an artifact asked
              "staff": { "model"?, "effort"? } | null,                           // staff's override
              "sort": { "model"?, "effort"? } | null }                           // what the sort chose
Decision    { "id": uuid, "key": string,              // key: the artifact's id for it, "adr-number"
              "station": StationKind, "artifact_id": uuid,
              "question": string, "why": string | null,
              "options": [{ "label": string, "effect": string | null, "recommended": bool }],
              "other": bool,                          // an answer of one's own is allowed
              "blocking": bool,                       // asked by a needs_human run: the item waits for it
              "status": "open" | "answered" | "dropped",
              "answer": null | { "choice": int | null, "other": string | null, "note": string | null,
                                 "by": { "name": string | null }, "at": time },
              "asked_at": time }
Message     { "id": int, "at": time, "from": "reporter" | "tester" | "staff" | "agent",
              "name": string | null, "body", "files": [FileRef] }
Assistant   { "status": "idle" | "offline" | "starting" | "working" | "waiting" | "failed",
              "idle_seconds": int }   // the item's org's triage_idle_seconds, else the board's default;
                                      // offline: queued, no runner seen in the last minute;
                                      // failed: the last conversation run was an error
Entry       { "id": int, "at": time, "kind": string,
              "actor": { "kind": ActorKind | "system", "name": string | null },
              "data": object }
```

```
StationView { "station": StationKind, "column": State | null, "place": int | null,
              "model": string | null, "effort": Effort | null,     // the workflow's; null: the runner's default
              "budget": { "tokens", "seconds", "usd_micros" } | null, "runner_labels": [string],
              "tools": { "tools": [string], "git": [string], "commands": bool,  // what its agent may do;
                         "edits": bool, "refused": [string] },             // the runner enforces it
              "definition": { "version": "1" | "custom-<n>", "body", "custom": bool },
              "active_lessons", "proposed_lessons", "runs_30d",
              "sent_back_30d", "sent_back_previous_30d" }   // does it improve?
Lesson      { "id", "station", "text", "status": "proposed" | "active" | "rejected" | "retired",
              "item_key", "artifact_id", "feedback",        // where a run proposed it
              "created_at", "created_by", "decided_at", "decided_by" }
```

```
Insights    { "days", "open": [{ "column", "items" }],            // open items per column
              "waiting": { "reporter", "approval", "held", "blocked", "tester" }, "working",
              "weeks": [{ "starts", "filed", "done", "wont_do" }],  // eight weeks, oldest first
              "kinds": [{ "kind": "feature" | "bug" | "task", "open", "filed", "done" }],
              "cycle_hours": Spread,                              // filing to done, items done in the window
              "column_hours": [{ "column" } + Spread],            // stays that ended in the window
              "stations": [{ "station", "runs", "pass", "fail", "needs_human", "error", "sent_back",
                             "median_seconds", "active_lessons" }],
              "pull_requests": { "synced_at": time | null,        // null: not connected to GitHub
                                 "open", "draft", "opened", "merged", "merge_hours": Spread,
                                 "from_board", "additions", "deletions",
                                 "weeks": [{ "starts", "opened", "merged" }],
                                 "repositories": [{ "repository", "open", "opened", "merged" }] },
              "commits": { "synced_at", "total", "merges", "ai",   // ai: Co-Authored-By names Claude
                           "kinds": [{ "kind", "count" }],        // Conventional Commit types; "other"
                           "weeks": [{ "starts", "count", "feat", "fix" }],
                           "repositories": [{ "repository", "count" }] } }
              // pull requests and commits are repository-wide
Spread      { "count", "median": number | null, "p90": number | null }
```

Timeline kinds and their `data`:

| `kind` | `data` |
|---|---|
| `filed` | `{ "state", "part_of"?, "number"? }`; an epic's `state` is `"open"` |
| `moved` | `{ "from", "to", "reason"?, "outcome"?, "approved"?: { StationKind: artifact id }, "follows"?: item key, "ship_on_verify"?: true, "auto_fix"?: object, "duplicate_of"?: item key }`: `duplicate_of` when the board closed it as a duplicate (actor `system` for a triage's ruling, the person for staff's); `follows` when the board moved it after its parts or its parent (actor `system`); `auto_fix` when the review's fix loop moved it (actor `system`): `{ "round", "max_rounds", "artifact_id", "findings": int }` back to Build, `{ "round" }` back to Review. History written by an earlier version names the old states |
| `auto_fix_exhausted` | `{ "station": "review", "artifact_id", "rounds", "max_rounds", "findings": [Finding] }` — the review still found blocking or major problems after the project's last fix round; the item is held in Review for staff (actor `system`) |
| `split` | `{ "parts": [{ "key", "number", "title", "repository", "after": [item key], "waits": [{ "key", "until" }] }] }` |
| `blocked` | `{ "by", "until" }` |
| `unblocked` | `{ "by", "reason" }` |
| `skipped` | `{ "station", "reason" }` — staff skipped a station that held the item |
| `lesson_proposed` | `{ "lesson_id", "station", "text" }` — a run that carried feedback proposed a lesson |
| `job_queued` | `{ "job_id", "station" }` |
| `job_requeued`, `job_expired` | `{ "job_id", "station" }` |
| `cap_reached` | `{ "station", "spent_usd_micros", "cap_usd_micros" }` |
| `artifact` | `{ "artifact_id", "station", "verdict", "summary", "cost_usd_micros", "flags": [string] }`; a sort's (`station: "sort"`) has actor `system` and is staff only |
| `sent_back` | `{ "station", "feedback": string \| null }` |
| `contract` | `{}` — staff edited the contract |
| `forge` | `{ "event", "url", "ignored": string \| null, "via"?: "sync" }`: `via` when the history sync saw the change (the webhook's event name, `pull_request.merged` for a merge); the sync records only what moved something |
| `thinking` | `{ "station", "model", "effort", "by": "artifact" \| "staff", "artifact_id"?, "from"?: StationKind }`: an artifact asked the next station for a model and effort (actor `agent`, on the part or item where that station runs), or staff set or cleared theirs (the override as it now is) The sort's: `{ "station", "model", "effort", "by": "sort", "complexity", "confidence" }`, actor `system`, staff only |
| `behind` | `{ "by": part key, "url": string \| null }`: the part it stacks on got new commits (actor `system`) |
| `caught_up` | `{}`: its build passed after it was behind |
| `retargeted` | `{ "url", "by": part key, "from": branch, "to": branch }`: the part it stacked on was merged, and the board pointed its pull request at the default branch |
| `retarget_skipped`, `retarget_failed` | `{ "url", "by", "reason" }` or `{ "url", "by", "error" }`: the board could not retarget it (no GitHub token, or GitHub refused); retarget it by hand |
| `project` | `{ "from", "to" }` — staff moved the item (and its parts) to another project; slugs |
| `space` | `{ "from", "to", "reason"? }` — staff moved the item (and its parts) to another space; the spaces' names, `null` for internal; staff only |
| `priority` | `{ "from", "to", "reason"? }` — staff set the priority; staff only. The sort's: `{ "from", "to", "by": "sort", "confidence" }`, actor `system` |
| `labels` | `{ "added": [string], "removed": [string] }` — staff changed the labels; staff only. The sort's add `"by": "sort", "group", "confidence"`, actor `system`; staff answering a sort's decision add `"group"` |
| `decision_asked` | `{ "key", "question", "blocking": bool, "station": StationKind }` — a run asked staff a decision (actor `agent`; `system` for a sort's); staff only |
| `decision_answered` | `{ "key", "question", "answer", "by": { "name": string \| null } }` — staff answered it; `answer` is the option's label or their own text; staff only |
| `epic_added` | `{ "epic", "member" }` — on both the epic's and the member's timeline; a reporter or tester sees it only when they see both the epic and the member |
| `epic_removed` | `{ "epic", "member", "reason" }` — on both timelines, seen as `epic_added`. Moving the member to another project says `moved to project <slug>` |
| `follow_up` | `{ "origin", "follow_up", "released_version": string \| null, "possible_regression"?: true }` — a follow-up was filed, on both the origin's and the follow-up's timeline, actor the person who filed it; a reporter or tester sees it only when they see both. `possible_regression` when a triage (actor `agent`) or staff named an item closed as done as what it duplicates: it is linked as a follow-up instead |
| `duplicate` | `{ "item", "original", "by": "triage" \| "staff" }` — the item was closed as a duplicate of the original, on both timelines, actor `system` for a triage's ruling and the person for staff's; a reporter or tester sees it only when they see both |
| `duplicate_suspected` | `{ "item", "original" }` — a triage held the item for staff, naming what it may duplicate; staff only |
| `epic_closed` | `{ "reason" }` — staff closed the epic as won't do |
| `epic_reopened` | `{ "reason"? }` when staff reopened it, `{ "because": "member_reopened" \| "member_added" }` when a done epic reopened by itself (actor `system`); the second is staff only |

## Chat

A person's own assistant, in its own menu entry. It reads the board as its owner (a reporter's
chat sees their space's items, never an internal one; staff's sees the org), answers about an
item's state, and **proposes** writes the owner confirms. Each turn runs on a runner (Claude
Code). An org without a chat file has no chat: every route below answers 404 (the app shows the
Chat entry when `GET /orgs/{key}/chats` answers 200; `/me` is unchanged).

| Method | Path | Who | Body | Returns |
|---|---|---|---|---|
| GET | `/orgs/{key}/chat` | staff | — | `{ "version", "file": ChatFile, "created_at", "created_by", "key": bool }` (`key`: Jev's `THRUM_OPENROUTER_KEY` is set), 404 when the org has none |
| PUT | `/orgs/{key}/chat` | staff | `ChatFile`, or `null` to remove it | the view above; 204 for `null`; 422 lists every problem |
| GET | `/orgs/{key}/chats` | member whose role the file lists (404 otherwise) | — | `{ "chats": [Chat], "allowed": bool, "today": { "spent_usd_micros", "cap_usd_micros", "resets_at" }, "limits": { "max_messages_per_chat", "max_usd_micros_per_chat" } }`, the caller's own, newest first. `allowed`: a message may be sent now (false once the daily cap or the org's monthly cap is reached); `cap_usd_micros` 0 is no daily cap. `limits`: what one chat of the caller's may hold, as their member limits make it; 0 is no limit. A chat at either limit takes no more messages (see `Chat`'s `person_messages` and `spent_usd_micros`) while `allowed` stays true: a new chat may |
| POST | `/orgs/{key}/chats` | same | `{ "title"? }` | `Chat` |
| GET | `/chats/{id}` | its owner | — | `Chat` |
| PATCH | `/chats/{id}` | its owner | `{ "title" }` | `Chat` |
| DELETE | `/chats/{id}` | its owner | — | 204; its messages, turns and proposals go with it |
| GET | `/chats/{id}/messages` | its owner | query `after` (a message id: the last one returned), `wait` (≤ 30 s) | `{ "messages": [ChatMessage], "assistant": AssistantStatus, "changed": bool, "updated_at" }`. `changed`: the chat changed while this request waited (a new line, its turn, or a proposal shown, confirmed, rejected or expired): read the whole chat again, as earlier messages' proposals may have changed |
| POST | `/chats/{id}/messages` | its owner | `{ "body" }` (1–20 000 characters) | `ChatMessage` (the person's), and a turn is queued; 409 `a turn is already running` while one is queued or leased; 422 when the daily cap or the org's monthly cap is reached, or the chat holds its limit of the owner's messages or spent its cost limit (the refusal is also written as a `board` line) |
| POST | `/chats/{id}/proposals/{pid}/confirm` | its owner, **session only** | none (an empty body or `{}`) | `ChatProposal` (`confirmed` with `result`, or `failed` with the reason); 409 when not `proposed`, past `expires_at` (it becomes `expired`), or before its turn replied |
| POST | `/chats/{id}/proposals/{pid}/reject` | its owner, session only | none (an empty body or `{}`) | `ChatProposal`; 409 as for confirm |
| GET | `/orgs/{key}/members/{user_id}/chat-limits` | staff | — | `MemberChatLimits`; 404 when the user is not a member of the org or the org has no chat file |
| PUT | `/orgs/{key}/members/{user_id}/chat-limits` | staff | `{ "max_messages_per_chat"?: int \| null (0–10 000), "max_usd_micros_per_chat"?: int \| null, "daily_usd_micros"?: int \| null }` (a field left out is null; unknown fields refused) | `MemberChatLimits`; 422 lists every negative value and a message limit above 10 000; 404 as for `GET` |

```
Chat            { "id", "org", "title": string | null (null until the assistant names it on
                  its first answer, or its owner renames it), "created_at", "updated_at",
                  "last_message": ChatMessage | null,
                  "person_messages": int (the messages its owner sent in it),
                  "spent_usd_micros": int (its turns' cost, their Jev calls included) }
MemberChatLimits { "max_messages_per_chat": int | null, "max_usd_micros_per_chat": int | null,
                  "daily_usd_micros": int | null (staff's values for the member: null is the
                  chat file's default, 0 no limit),
                  "effective": { "max_messages_per_chat", "max_usd_micros_per_chat",
                                 "daily_usd_micros" } (what applies: each value above, else
                  the file's `limits.max_messages_per_chat`, `limits.max_usd_micros_per_chat`,
                  `limits.daily_usd_micros_per_user`),
                  "updated_by": string | null (a name), "updated_at": time | null }
ChatMessage     { "id": int (increasing within the board), "author": "person" | "assistant" | "board", "body", "created_at",
                  "model": string | null, "effort": string | null,
                  "cost_usd_micros": int | null (model, effort and cost are staff's only:
                  null for a reporter's or tester's chat), "proposals": [ChatProposal] }
ChatProposal    { "id", "action": ChatAction, "status": "proposed" | "confirmed" | "rejected"
                  | "failed" | "expired", "result": string | null, "item": string | null (key),
                  "item_title": string | null (the item the action is on, as it was titled when
                  proposed), "before": { "state" } | { "priority" } | { "labels": [label] } | null
                  (for move, priority and labels: the item's value when it was proposed, so a
                  card reads "normal → high"; null for the other kinds),
                  "decided_at": time | null (also when it expired), "expires_at": time }
ChatAction      { "kind": "file_item", "project": slug, "item_kind": "bug" | "feature" | "task",
                  "title", "body" }         (a reporter's or tester's item goes to their space,
                                              staff's is internal; no space is named)
              | { "kind": "say", "item": key, "body" }
              | { "kind": "move", "item": key, "to": state }                 (staff)
              | { "kind": "priority", "item": key, "priority": "urgent" | "high" | "normal" | "low" } (staff)
              | { "kind": "labels", "item": key, "add": [label], "remove": [label] }  (staff)
              | { "kind": "follow_up", "item": key, "title", "body" }
AssistantStatus { "state": "idle" | "offline" | "queued" | "working" | "failed", "detail": string | null
                  (while working, the model and effort for staff only; null for a reporter or tester) }
```

A chat's `assistant` is `queued` while its turn waits for a runner, `offline` once it has waited
longer than `queue_seconds / 2` with no runner online that takes chat turns, `working` while
leased, `idle` otherwise; an expired turn is a `board` line, not a state.

**Confirming** runs the action at that moment with the owner's current access, through the same
rules as the endpoint it mirrors (`POST /orgs/{key}/items`, `POST /items/{key}/messages`, the
move, priority, labels and follow-up endpoints), in one transaction; its `result` is the new or
changed item's key, or the refusal's message. Either way a `board` line records it. A chat
token can never confirm.

### The chat file

```
ChatFile { "roles"?: ["staff" | "reporter" | "tester"] (default all three),
           "instructions"?: string (≤ 20 000; the org's words for the assistant),
           "models": { name: { "input_per_mtok": decimal, "output_per_mtok": decimal } } (1–12),
           "max_price_per_mtok": { "input": decimal, "output": decimal },
           "default": { "model", "effort" } (used when Jev does not answer),
           "jev"?: { "model"? (default "typesafe/jev-1.13"), "timeout_seconds"? (1–60, default 20),
                     "instructions"? },
           "tiers": [{ "complexity": kebab-case, "criteria", "model", "effort" }] (1–8, simplest first),
           "actions"?: { "staff"|"reporter"|"tester": [ChatAction kind] } (default: reporter and
                        tester file_item, say, follow_up; staff all six; a role left out of a
                        given map proposes nothing),
           "limits"?: { "max_usd_micros_per_turn"? (0 = no ceiling of its own, default 0),
                        "max_steps_per_turn"? (1–100, default 20),
                        "max_messages_per_chat"? (0–10 000, 0 = none, default 30),
                        "max_usd_micros_per_chat"? (0 = none, default 2 000 000),
                        "daily_usd_micros_per_user"? (0 = none, default 2 000 000),
                        "timezone"? (IANA, default "UTC") },
           "history_messages"? (1–200, default 40), "idle_seconds"? (60–86 400, default 600),
           "queue_seconds"? (10–3 600, default 120), "proposal_seconds"? (60–604 800, default 86 400),
           "runner_labels"?: [string], "tools"?: [string] (default ["mcp__thrum__search_items", "mcp__thrum__read_item", "Bash(thrumctl:*)"]),
           "search"?: { "min_similarity"?: number (0 < s ≤ 1, default 0.40: the similarity a
                        question needs with an item, lower than the board's item floor),
                        "every_word"?: bool (default true: add the items holding every word
                        of the question after the matches by meaning) } }
```

`decimal` is a string of US dollars (`"3.00"`), parsed to micro-dollars without a float.
Refused: a tier or `default` naming a model not in `models`; a model priced above
`max_price_per_mtok` (input or output); an effort that is not `low`, `medium`, `high` or `max`;
an action a role could not take by hand (`move`, `priority`, `labels` for a reporter or tester;
`follow_up` is anyone's who sees the shipped item); duplicate complexities; a
`timezone` PostgreSQL does not know. `effort` is passed as Claude Code's `--effort`.
`docs/examples/chat-example.json` is SB's; the default is `claude-sonnet-5-5` at `medium`.

### A turn

- **Jev first.** When a person's message is stored, the board asks Jev one `score` question
  (`complexity` on the file's tiers, each tier's `criteria` as the option's) about the
  message and the chat's last 6 000 characters, outside the message's transaction. Its tier
  sets the turn's `model` and `effort`; no key, an error or no answer within
  `jev.timeout_seconds`: the file's `default`. Jev's `usage.cost` is part of the turn's cost.
- **Leased like a job.** `POST /runner/lease` takes `"chat": true` from a runner that runs chat
  turns; it may then answer `{ "chat": ChatTurn, "chat_token", "lease_seconds" }` instead of a
  job, when a queued turn matches the runner's labels (the file's `runner_labels`). Jobs and
  turns go out in the order they were queued, turns before jobs of priority `normal` or lower.
- **The chat token** acts as the chat's owner in the chat's org, **read only**: every `GET`
  answers as it would for them. Its only writes are `POST /runner/chat-turns/{id}/proposals`,
  `…/reply` and `…/heartbeat`; anything else is 403 `the chat may only propose`. It dies when
  the turn ends or its lease expires.

```
ChatTurn { "id", "chat_id", "org", "owner": { "name", "role", "space": Space | null },
           "message": ChatMessage (the person's), "history": [ChatMessage] (up to
           history_messages, oldest first, without this message), "session": string | null
           (the Claude Code session this runner last used for the chat, when it was this
           runner), "model", "effort", "max_usd_micros" (0: no dollar ceiling), "max_steps",
           "tools": [string],
           "instructions": string, "actions": [ChatAction kind], "board_url": string
           (THRUM_PUBLIC_URL, "" when the board has none), "titled": bool (the chat has a
           title; until it has, the runner asks the assistant for one) }
```

| Method | Path | Who | Body | Returns |
|---|---|---|---|---|
| POST | `/runner/chat-turns/{id}/heartbeat` | chat token | — | `{ "lease_seconds" }` |
| POST | `/runner/chat-turns/{id}/proposals` | chat token | `ChatAction` | `ChatProposal` (`proposed`), shown with the turn's reply; 422 when the role's `actions` do not list it or it is malformed (the reason says which, for the agent to tell the person) |
| POST | `/runner/chat-turns/{id}/reply` | chat token | `{ "body", "model"?, "cost_usd_micros"?, "session"?, "error"?: bool, "title"?: string (1–80) }` | `ChatMessage` (the assistant's); the turn is done and the token dies. Proposals made in the turn attach to this message. `error: true` is a run that failed: the body says why. `title` names the chat when it has no title yet (a title its owner set is kept); the runner takes it from the agent's first answer |

A turn not replied to before its lease expires is retried once on another lease, then ends
with a `board` line `The assistant did not answer.`; its undecided proposals expire with it. A
turn no runner took within `queue_seconds` ends with a `board` line saying so. A turn whose owner
no longer has a chat in the org when it would be leased is `refused` with a `board` line.

### Limits

Three of the file's limits are defaults each member may have their own of, set by staff
(`MemberChatLimits`): `max_messages_per_chat`, `max_usd_micros_per_chat` and the daily
cap `daily_usd_micros_per_user`. A member's null is the file's value; 0 is no limit.

- A message is refused (422, and a `board` line) when the owner's chat spend since 00:00 in
  the file's `timezone` has reached their daily cap, or when the org's month spend has reached
  `monthly_cap_usd_micros`. Month spend counts artifacts, chat turns and their Jev calls.
- Then, when the chat already holds the owner's limit of messages (`This chat reached its 30
  messages; start a new chat.`) or its turns (with their Jev calls) have cost its limit (`This
  chat spent $2.00 of its $2.00; start a new chat.`).
- A turn's dollar ceiling (`ChatTurn.max_usd_micros`, Claude Code's `--max-budget-usd`), set
  when it is queued, is the smallest positive of the file's `max_usd_micros_per_turn` (when
  above 0), what the chat has left of its cost limit, and what the owner has left of their
  daily cap. When none applies it is 0: no ceiling, and the runner passes no
  `--max-budget-usd`. Its run is also limited to `max_steps_per_turn` agent turns.

## Runners

| Method | Path | Token | Body | Returns |
|---|---|---|---|---|
| POST | `/runner/lease` | runner | `{ "job_id"?, "wait"?, "chat"?: bool, "tasks"?: bool, "routines"?: bool, "mcp_commands"?: bool }` | `{ "job": job/v3, "job_token", "lease_seconds", "env": { NAME: value }, "github_tokens"?: { "owner/name": token }, "connections"?: Connections }`, or 204 when nothing matches the runner's labels. With `wait` (seconds, at most 30) it answers as soon as a job is queued; jobs queued together go out by their item's priority (a part's parent's), then in the order they were queued. `env` holds the org secrets this run receives as environment variables ("Secrets"); the runner passes them to the agent's process only and takes their values out of what it reports. `github_tokens`, for a review job only, are installation tokens of the org's GitHub App for the job's repositories whose owner it is installed on, allowed to write pull requests and nothing else, minted for this lease and stored nowhere: the runner posts the review with them, so it appears as the app; absent when the app is not installed there, and the runner then uses its own credentials. Every job carries the item's `conversation` as it stands at the lease, files included; triage talks in it, the other stations read it. `station.model` and `station.effort` are staff's choice, else what an earlier artifact asked under the step's ceiling, else the step's; `station.chosen_by` says which. A job queued in earlier versions is still `job/v2` |
| POST | `/runner/jobs/{id}/heartbeat` | job | — | `{ "lease_seconds" }` |
| GET | `/runner/jobs/{id}/search` | job, `read_item`; triage, plan, spec or review | query `q` (at most 2,000 characters) | `[{ "item": RelatedItem, "similarity": float \| null }]`, at most five: the items of the job's scope like the text: naming one of its identifiers first, then by meaning (the text embedded), else by words. 403 for another station, 422 for an empty `q` |
| GET | `/runner/jobs/{id}/items/{key}` | job, `read_item`; triage, plan, spec or review | — | `{ "key", "title", "body", "state", "outcome", "stations": [{ "station", "summary", "body" }] }`: an item the job may read (its own, its parent, one of its scope), with its latest passing triage, plan, spec and close (bodies up to 6,000 characters). 404 for any other |
| GET | `/runner/jobs/{id}/decisions` | job, `read_item`; triage, plan, spec or review | query `q` (optional) | `[{ "item", "question", "answer", "answered_at" }]`: decisions staff answered on the job's item and its space's items, newest first, at most 30 |
| GET | `/runner/jobs/{id}/artifacts/{artifact_id}` | job | — | an artifact (`v2` or `v3`) the job may read |
| POST | `/runner/jobs/{id}/files?name=…&media_type=…` | job | the raw bytes (≤ 20 MB) | `{ "name", "media_type", "sha256", "bytes" }` |
| GET | `/runner/jobs/{id}/messages` | job, `read_messages` | query `after`, `wait` | `{ "messages": [Message] }` after `after`, waiting up to `wait` seconds for one |
| POST | `/runner/jobs/{id}/messages` | job, `write_message` | `{ "body" }` | `Message`: the agent writes in the item's conversation |
| GET | `/runner/jobs/{id}/messages/{message_id}/files/{n}` | job, `read_messages` | — | a file of the item's conversation, for the agent to look at |
| POST | `/runner/jobs/{id}/artifact` | job | an `artifact/v2` or `artifact/v3` (a part's key needs `v3`) | `{ "accepted": true, "flags": [string] }`, and the job token dies; 422 lists every problem and leaves the job leased, so a corrected artifact can follow |

## Forge and products

| Method | Path | Auth | Body |
|---|---|---|---|
| POST | `/forge/github/{org_key}` | `X-Hub-Signature-256: sha256=<hmac of the body with the webhook secret>` | a GitHub webhook (`push`, `pull_request`, `release`, `ping`) |
| POST | `/forge/github-app` | `X-Hub-Signature-256` with the GitHub App's webhook secret (`THRUM_GITHUB_APP_WEBHOOK_SECRET`) | the app's webhook, for every installation: routed to the org that connected the event's `installation.id` and handled as that org's own webhook; `installation` (`deleted`, `suspend`, `unsuspend`) and `installation_repositories` (`added`, `removed`) keep the board's record of the installation. An installation no org connected answers 200 with `ignored`. Orgs without the app keep their own webhook |
| POST | `/handoff/{org_key}/reports` | `X-Thrum-Signature: sha256=<hmac of the body with the handoff secret>` (**deprecated:** `X-Cairn-Signature` is still read, for one release) | see below |

A product's *Report a problem* button posts

```json
{
  "report_id": "a unique id per report, for retries",
  "issued_at": "2026-10-17T09:00:00Z",
  "reporter": { "external_id": "u-17", "email": "ana@client.example", "name": "Ana" },
  "space": { "external_id": "company-4", "name": "Acme Travel" },
  "project": "the project slug the report is about; optional when the org has one project",
  "item": { "title": "…", "body": "…", "kind": "bug", "context": { "page": "/reports" } }
}
```

and gets `{ "key": "SB-12", "login_code": "…" | null, "url": "…" }` — `url` opens the item in the app, when the board knows its public address (`THRUM_PUBLIC_URL`). `login_code` is null, and `url` a plain link to the item, for anyone who can sign in another way (staff, an admin, or an account with a password or a second factor) and for anyone who also belongs to another org. A product vouches for its own reporters, never for the board's staff or another org's people. `issued_at` must be within five minutes;
the same `report_id` returns the same item. `space` is the company the reporter works for,
created on its first report and matched by `external_id` after that. **Deprecated:** the
same object under its old key `client` is still read, for one release; a report
that names both is 422. The app opens `/#/exchange?code=<login_code>`
and trades the code for a session (`/auth/exchange`, valid fifteen minutes, once).

### Releases

A `release` event with action `published` (and the history sync, which reads each repository's
releases of the last 90 days) is matched by its commits, never by keys in its notes:

- **What it contains.** The commits GitHub's compare gives between the previous published
  release's tag of the repository and this one (`GET /repos/{owner}/{name}/compare/{prev}...{tag}`),
  or every commit of the tag for a first release, with `CAIRN_GITHUB_TOKEN`.
- **What it matches.** The pull requests that items and parts link whose merge commit is among
  them. The board keeps a pull request's merge commit from the `pull_request` `closed` event
  (`merge_commit_sha`) or the sync's read; when it does not know one for an item that is not
  closed, it asks GitHub (`GET /repos/{owner}/{name}/pulls/{n}`). A pull request counts in the
  first release that contains it.
- **What a match does.** Every matched item and part, whatever its column, gets a `release` link
  (the release's URL, its tag as title), `released_version`, and a `released` event (`forge`:
  `{ url, tag, pull_requests }`).
- **Close on release.** An item or part in Ship closes as done (the forge's Ship → Close) once
  each merged pull request it links is in a release: an item that touches two repositories waits
  for both. A pull request closed unmerged does not count; one whose end the board does not know
  holds it. A parent follows its parts. A matched item outside Ship is linked only; it closes as
  it enters Ship.
- **Answer.** `{ "event": "release.published", "items": [{ "key", "closed", "ignored" }] }`,
  `ignored` saying why an item did not close. A release matched before, or one the board cannot
  read (no token), answers `items: []` with `ignored`. A release GitHub refused to describe is
  left for the next sync.

### Ship on verify

In a project with `ship_on_verify`, a passing verification moves the item from Test to Ship
once nothing else runs in Test: the board's move (actor `system`, `moved` with
`ship_on_verify: true`), not a station's. A verification that does not pass leaves it in Test,
where a tester passes it or fails it back to Build as before. Without the option a tester
passes it.

`GET /healthz` returns `ok`. A path under `/api/v1` that matches no route answers 404 `not_found`.

## What a station's artifact does

A column's stations run in order: entering the column queues the first, and each
pass queues the next. A station that does not pass holds the item there (`waiting.kind`
`held`) until it runs again, is sent back or is skipped.

**Who it waits for**. `waiting.on` says who must act: `reporter` for `reporter`,
`staff` for `held` and `approval`, `tester` for `tester`, `null` for `blocked`. `needs_you` is
decided per request from the caller's access, on the items they can see: staff for `staff`, and
for `reporter` on an item they filed; a reporter for `reporter`; a tester for `tester`, and for
`reporter` on an item they filed. Lists, item reads, an epic's members and its
`progress.needs_you` all say it the same way, so the apps and `thrumctl` agree.

| Station, verdict | Effect on the item |
|---|---|
| any, pass, with `next` (v3) | kept for the next station of the chain that the workflow runs, and its next run gets it under its step's ceiling ("Thinking") |
| triage, pass | the contract is written from Directive, Context and Verification; the plan starts |
| triage, needs_human with Questions | the chat waits for the reporter (`waiting.kind` `reporter`) |
| triage, fail, with `duplicate_of` (v3) | by the original's standing ("Duplicates"): open or closed as won't do, the item closes as won't do with the link, the original gets its evidence, and its reporter gets the original's updates; closed as done, it follows the original up as a possible regression and stays held |
| triage, needs_human, with `duplicate_of` (v3) | `duplicate_suspected` for staff, or a possible regression as above |
| triage, any but error | the board asks staff open decisions about items like it outside its space ("Duplicates") |
| build, pass | its pull request links are kept; the item stays in Build until the pull request is ready, unless the review's fix loop brought it there: then it returns to Review at once ("The review's fix loop"). A part is no longer behind, and the parts stacked on it in its repository start |
| review, any | the GitHub reviews it links (`…/pull/<n>#pullrequestreview-<id>`, kind `other`) are kept on the item or part |
| review, fail | in a project with `auto_fix`, while rounds are left, the item moves back to Build with the blocking and major findings as the build's feedback; after the last round, or without the option, it is held in Review ("The review's fix loop") |
| review, pass, with only minor or nit `findings` | nothing moves: the item waits in Review for the merge, the findings are advice on GitHub |
| verify, pass | in a project with `ship_on_verify`, the item moves to Ship once nothing else runs in Test ("Ship on verify"); otherwise it waits for a tester |
| any, needs_human, with `decisions` (v3) | the decisions are kept as *blocking*: the item is held until staff answer them, and answering the last one runs the station again with the answers ("Decisions") |
| plan or spec, pass, with `decisions` (v3) | the decisions are kept as *open*: approving that plan or spec is 409 until each is answered |
| spec, pass, with `parts` | approving it files the parts (`SB-11.1` on, each in Build) and queues the builds of those that wait for nothing; the parent builds nothing. Each part's build gets its `parts[].thinking`, else the spec's `next` |

A move out of a column cancels that column's open runs. Close runs the close station only for
an item that will not be done.

### The review's fix loop

- **The review reviews the pull request.** The runner checks out the head of each pull request
  the item (a part: its own) links on GitHub, and the branch it targets; the review reads the
  diff with read-only git, following the repository's CLAUDE.md and its
  `.claude/skills/review/SKILL.md` when it has one. The check runs on the same head.
- **Findings.** A review lists what it found in `artifact/v3` `findings` (`Finding`, below) as
  well as in its `## Findings` section. A blocking or major finding fails it; with only minor and
  nit ones (or none) it passes; a pass with a blocking or major finding, or a fail whose findings
  are all minor or nit, is refused (422).
- **On GitHub.** The runner posts each run's findings on each pull request as one review, event
  `COMMENT` (never `APPROVE` or `REQUEST_CHANGES`), with an inline comment for each finding on a
  line, using its own GitHub token; the review's URL is a link of the artifact and then of the
  item. A rerun posts a new review; none is edited or deleted.
- **Back to Build.** In a project with `auto_fix`, a failing review moves the item (or part)
  Review → Build (`moved` with `auto_fix`), and the build runs with its blocking and major
  findings as `feedback`, one line each: `- [major] src/a.rs:12: what is wrong Fix: the change`.
  The build commits the fixes on the same branch and pushes; when it passes, the item moves back
  to Review by itself, because its pull request is already ready for review. The check runs
  first, then the review.
- **The rounds.** A review job carries `auto_fix: { rounds, max_rounds }`: the rounds made since a
  person or the forge last moved the item, or staff last sent one of its stations back. Once
  `rounds` is `max_rounds`, a review that still fails answers `needs_human` (the runner's
  Handover lists the open findings), the item is held in Review, and the timeline says
  `auto_fix_exhausted` with those findings. Staff send the build or the review back (the count
  starts again), skip the review, or move the item.
- **Off** (the default), a failing review holds the item in Review, and Build → Review waits for
  the pull request's `ready_for_review` or staff, as before. On for org SB's acme project
  (migration 0019).

```
Finding     { "severity": "blocking" | "major" | "minor" | "nit",
              "repository"?: string,                  // the repository's name; when the item has PRs in several
              "file", "line"?: int,                   // from 1, in the PR's version; absent for a whole file
              "problem", "fix" }
```

### Station definitions, lessons and related items

- **What a job's instructions are.** A job's `station.instructions` is the org's
  definition of the station (or the built-in one), the result sections it writes, and the
  lessons it follows in the org. A job that carries feedback also asks for a `## Lesson`.
  `station.version` names the definition.
- **What a returned lesson does.** A result with a `## Lesson` section, from a run that
  carried feedback, files a proposed lesson. Staff accept or reject it. Each job records the
  lessons it carried.
- **Related items.** Triage, plan and spec jobs carry `related`: up to five items of the same
  space like this one, each with its key, title, column, outcome and the summary of its
  latest spec, plan, close note or triage. How they are found: "Related items by meaning". An
  item closed as a duplicate is never listed, its original stands for it.

### Root context

- **What a job carries.** `context { org?, project? }` (`job/v3`): the latest org context and the
  item's project's, when either is kept, each at most 8,000 characters. The runner writes them
  first, as "What this org knows".
- **Proposals.** Once an org keeps a context, the board drafts its next version at most once a
  day, when five items closed, decisions answered or lessons accepted since its last version or
  proposal, or when staff ask (`POST /orgs/{key}/context/propose`). Staff accept (edited or
  not), reject, or it goes stale when they save another version. `THRUM_CONTEXT_MODEL` picks the
  model (the sort tuner's by default); `THRUM_OPENROUTER_KEY` as for the sort.

### Related items by meaning

- **One vector per item**, when `THRUM_EMBEDDINGS_URL` and `THRUM_EMBEDDINGS_MODEL` are set: its
  title, body, latest passing spec, plan, close or triage summary, and the last 4,000 characters
  of what people wrote in its conversation (stations' messages left out). Epics and parts have
  none. Embedded after filing and every 15 s while missing or stale.
- **Which items are related**: first the items that name one of the item's identifiers (another
  item's key, a code of six or more characters with a digit, a repository's pull request
  `api#351`) or its own key, most shared first; then, with a vector, the nearest vectors of the
  same model at or above `THRUM_EMBEDDINGS_MIN_SIMILARITY` (default 0.70), else the full-text
  search; five at most. A plan or spec job also matches through the sections of the related
  items' latest passing plans and specs (each section embedded, `artifact_chunks`), by the best
  of the item's vector and theirs, and its related item carries `excerpt { section, text }`
  (`job/v3`, at most 600 characters) of the section that matched. Found when the job is queued and again when it is leased or
  claimed. Never another space's items.
- **Status** (`GET /orgs/{key}/embeddings`, staff): `on`, `model`, `min_similarity`, `items`,
  `embedded`, `paused_until` (the refresh waits a minute after a failed call), `failing`
  (`{ since, cause }` while the org's calls fail). A change is an `embeddings_failed` or
  `embeddings_recovered` org event.
- **Related items** (`GET /items/{key}/related`, staff only): what a station of the item gets,
  with the similarity. No app shows them.
- **Search** (`GET /orgs/{key}/search`, any member): the same ranking for a text a
  person or their chat writes, over the items the caller may see (staff: the org; a reporter or
  tester: their space's), up to 20. A station's own search is `/runner/jobs/{id}/search`.
- **Marks** (`related_marks`): whether a pair is related, by source. A tuning run's
  judge marks the candidates it was asked (`judge`); the board marks the pair when it
  closes a duplicate or staff rule one (`duplicate`) and when a passing plan or spec
  names one of its related items in its body (`cited`); loaded marks are `import`; marks staff
  made on the item page by an earlier version stay (`staff`). They are the golden set the search is
  scored on.
- **Tuning** (`related_tunings`): at most weekly per org once 20 items changed, or on
  demand, a run judges the unmarked candidates (the 8 nearest with no floor, the best 5 by
  words, those sharing an identifier) of up to 40 items on a runner, as one `related_judge`
  board task ("Board tasks"; `THRUM_RELATED_JUDGE_MODEL` default `claude-sonnet-5-5`,
  `THRUM_RELATED_JUDGE_EFFORT` default `low`, `THRUM_RELATED_JUDGE_LABELS`), scores floors 0.50–0.85 and the current one, each with
  and without identifiers first, and proposes the best by F1 when it beats the current setting
  by 0.02 on at least 10 related pairs; else `no_better` with the cause. `RelatedTuning`: `id`,
  `status` (`running`, `proposed`, `no_better`, `failed`, `accepted`, `rejected`, `stale`),
  `started_at`, `finished_at`, `to_judge`, `judged` (the progress), `cost_usd_micros`,
  `base_min_similarity`, `base_identifiers`, `min_similarity` and `identifiers_first` (proposed;
  null otherwise), `scores { base, best, all }`, `cause`, `decided_by`, `decided_at`, `judge`
  (while running: `queued`, no runner took its task yet, or `leased`).
- **Board tasks**: work that belongs to no item. A runner whose lease says
  `"tasks": true` gets `{ "task": BoardTask, "task_token", "lease_seconds" }` when it has no job
  and no chat turn to take and its labels cover the task's; a `routine` only when the lease also
  says `"routines": true` ("Routines"), a task that starts a connection's command only
  with `"mcp_commands": true`; a routine's run and a check carry `connections`.
  `BoardTask`: `id`, `kind` (`related_judge`, `routine`, `connection_check`), `org`, `model`,
  `effort`, `max_usd_micros`, `payload`
  (for `related_judge`: `{ instructions, items: [{ key, state, text, candidates: [{ key, state,
  text }] }] }`). On the task token only: `POST /runner/tasks/{id}/heartbeat` (`{
  lease_seconds }`); `POST …/verdicts` `{ "verdicts": [{ "item": key, "related": [key] }] }`
  (`{ judged }`, the run's items judged so far; 422 for an item outside the task, a named key
  that was no candidate left out; 409 once the run ended); `POST …/finish` `{ "error"?,
  "cost_usd_micros" }` (204; the token is spent). Any other token is 401. A lease that ends
  unanswered queues the task again, at most three times, then fails it; a task no runner took
  within its time expires.
- **Scoring** (`GET /orgs/{key}/related/eval`, `thrumctl eval ORG`): a pair's verdict is staff's
  mark when there is one, else related when any source says so. Over the items with a mark,
  each search's "right among those given" counts only the pairs someone judged, so an unjudged
  pair never counts against it; "found" is the share of related pairs it gives; "left empty" is
  how many items with nothing related it gives nothing.

### Routines

A routine is an org's scheduled agent run that belongs to no item: it checks outside systems
(logs, traces, errors) through the MCP servers it names and proposes what it finds. Staff only;
anyone else gets 403 for the org's routes and 404 for a run or a finding.

| Method | Path | Token | Body | Returns |
|---|---|---|---|---|
| GET | `/orgs/{key}/routines` | staff | — | `[Routine]`, by name |
| GET | `/orgs/{key}/routines/{name}` | staff | — | `{ "routine": Routine, "runs": [RoutineRunSummary] }`, the latest 30 runs, newest first |
| PUT | `/orgs/{key}/routines/{name}` | staff | `RoutineBody` | `Routine`, created or replaced. 422 lists every problem, in this order: the name (`[a-z0-9][a-z0-9-]{0,47}`); the body's (title, project, instructions, time zone, schedule: five cron fields, two runs at least 15 minutes apart over the next 50; model, a `max_usd_micros` above 0, `max_turns` 1–200, `timeout_seconds` 60–7 200, `queue_seconds` 60–86 400, runner labels, connections named twice and their tools: each the server's name of it, never Claude Code's `mcp__<connection>__<tool>`, labels); a project that is none of the org's; each connection that is none of the org's; each tool that is none of its connection's catalog, once it is checked. An unknown field is 422 |
| DELETE | `/orgs/{key}/routines/{name}` | staff | — | 204: its runs and findings go, its queued run fails; items filed from it stay |
| POST | `/orgs/{key}/routines/{name}/run` | staff | `{}` | 202 `RoutineRunSummary`, queued; also while it is disabled. 409 while its last run is queued or running, or the org's monthly cap is reached |
| GET | `/routine-runs/{id}` | staff | — | `RoutineRun`. Each proposed finding not yet searched is searched once among the org's items (as staff; by meaning when the board embeds, else by words; at most 3) and keeps its `matches` |
| GET | `/orgs/{key}/routine-findings` | staff | query `status` (`proposed`, `filed`, `attached`, `dismissed`, `repeat`; none: all) | `[RoutineFinding]`, newest first, at most 200; searched as above. 422 for another status |
| POST | `/routine-findings/{id}/file` | staff | `{ "project"?, "item_kind"?, "title"?, "body"? }` (or none) | `RoutineFinding` (`filed`, with its `item`): an internal item filed in the caller's name, in the routine's project and kind unless named, its body the finding's with a line naming the routine and the run, with the routine's labels. Intake runs as for any item. 409 for a finding that is not `proposed` |
| POST | `/routine-findings/{id}/attach` | staff | `{ "item": key }` | `RoutineFinding` (`attached`): the finding as a message in the item's conversation, in the caller's name. 404 for an item of another org; 409 for a finding that is not `proposed` |
| POST | `/routine-findings/{id}/dismiss` | staff | — | `RoutineFinding` (`dismissed`): not a problem; a later repeat of it is not proposed. 409 for a finding that is not `proposed` |

```
RoutineBody { "title", "project": slug, "instructions", "schedule": "m h dom mon dow",
              "timezone"?: IANA name (UTC), "enabled"?: bool (true),
              "model"?: string (claude-sonnet-5-5), "effort"?: effort (medium),
              "max_usd_micros": int > 0, "max_turns"?: int (40),
              "timeout_seconds"?: int (1800), "queue_seconds"?: int (3600),
              "runner_labels"?: [string],
              "connections": [{ "connection": name, "tools"?: [tool] (none: every tool) }]
                (at least one, each the org's; a tool is the server's name of it,
                `query_loki_logs`, never `mcp__grafana__query_loki_logs`),
              "findings"?: { "item_kind"?: "bug" | "feature" | "task" (bug), "labels"?: [string] } }
Routine     { "name", "title", "project", "enabled", "schedule", "schedule_text" (in words),
              "timezone", "next_run_at": time | null (none while disabled),
              "last_run": RoutineRunSummary | null,
              "recent": [{ "id", "status", "created_at" }] (the latest 12 runs, newest first),
              "proposed": int (findings that wait),
              "body": RoutineBody (with its defaults), "updated_by": string | null, "updated_at" }
RoutineRunSummary { "id", "status": "queued" | "running" | "done" | "failed" | "expired" | "skipped",
              "trigger": "schedule" | "manual", "started_by": string | null,
              "summary": string | null, "cause": string | null, "cost_usd_micros",
              "proposed": int (new findings), "repeats": int (seen again),
              "created_at", "started_at": time | null (a runner took it),
              "finished_at": time | null }
RoutineRun  RoutineRunSummary − proposed, repeats + { "org", "routine", "routine_title",
              "report": Markdown | null, "reported_at": time | null,
              "findings": [RoutineFinding] (in the order reported) }
RoutineFinding { "id", "run_id", "routine", "routine_title", "title", "body",
              "severity": "info" | "low" | "medium" | "high" | "critical",
              "status": "proposed" | "filed" | "attached" | "dismissed" | "repeat",
              "repeat_of": id | null (the first finding of the same problem),
              "seen": int (how often the first one was seen), "last_seen_at",
              "item": FindingItem | null (filed as or added to),
              "matches": [FindingItem] (the org's items like it, for a proposed one),
              "decided_by": string | null, "decided_at": time | null, "created_at" }
FindingItem { "key", "title", "state": string | null, "outcome": string | null,
              "similarity": float | null }
```

- **Runs.** The background tick queues each routine whose `next_run_at` passed, then sets it to
  the schedule's next time after now: missed runs are not caught up. A scheduled run is
  `skipped`, with its `cause`, while the last one is queued or running or the org's monthly cap
  is reached. A run is a board task of kind `routine` (above); its spend counts in the month's.
- **The lease.** A runner gets a routine's task only with `"tasks": true, "routines": true`
  (and `"mcp_commands": true` when a connection it names is a command). The lease's
  `connections` ("Connections", below) are the ones it names; any left out fails the run with
  why, and the runner gets the next task instead. The payload never holds a value: `{ routine,
  title, instructions, connections: [{ connection, tools }], max_turns, timeout_seconds, known:
  [{ id, title, severity, status, seen, item: { key, state, outcome } | null }] }`, `known`
  being the routine's findings of the last 30 days that are not repeats, at most 40, most
  recently seen first.
- **The report**, on the task token, once: `POST /runner/tasks/{id}/report` `RoutineReport`
  `{ "summary" (1–300 characters), "report"?: Markdown (≤ 60 000), "findings"?: [{ "title"
  (1–200), "body"? (≤ 8 000), "severity", "same_as"?: a known finding's id }] (≤ 20) }` →
  `{ "proposed": int }`; 422 lists every problem, 409 once it reported, 404 when its routine was
  deleted. A finding whose `same_as` names one of the routine's findings is a `repeat` of its
  first (whose `seen` and `last_seen_at` move), unless that one's item is closed: then it is
  proposed again with `repeat_of` set. An unknown `same_as` is a new finding. Then `POST
  …/finish`: the run is `done` with the task's cost, `failed` with its error, or `failed` ("the
  run sent no report") when it finished without one.

### Connections

An org's MCP servers, saved once and granted to station kinds, the board chat by role, and the
routines that name them. Staff only (403 for anyone else).

| Method | Path | Token | Body | Returns |
|---|---|---|---|---|
| GET | `/orgs/{key}/connections` | staff | — | `[Connection]`, by name |
| GET | `/orgs/{key}/connections/{name}` | staff | — | `Connection` |
| PUT | `/orgs/{key}/connections/{name}` | staff | `ConnectionBody` | `Connection`, created or replaced; a changed server forgets its check. 422 lists every problem: the name (`[a-z0-9][a-z0-9-]{0,31}`, not `thrum`), the title, the url (http or https) or command, header and variable names, a credential-looking header or variable (`authorization`, `token`, `secret`, `password`, `api-key`, `cookie`) whose value names no `${NAME}`, a `${` left open, a name that is not a secret's or is the board's own, a station granted twice, a tool name (the server's, never Claude Code's `mcp__<name>__<tool>`), a chat grant with no role, then each named secret not marked for connections, then each granted tool that is none of the catalog's (only while the server is unchanged since its check) |
| DELETE | `/orgs/{key}/connections/{name}` | staff | — | 204; 409 while a routine names it |
| POST | `/orgs/{key}/connections/{name}/check` | staff | `{}` | `Connection`: an HTTP server asked for its tools at once (`health` `ok` or `failed`); a command's check queued for a runner with `--mcp-commands` (`checking`) |

```
ConnectionBody { "title", "description"?: string (the agents read it), "template"?: string,
              "enabled"?: bool (true),
              "server": { "type": "http", "url", "headers"?: { name: string } }
                      | { "type": "stdio", "command", "args"?: [string], "env"?: { NAME: string } },
              "grants"?: { "stations"?: [{ "station": station kind, "tools"?: [tool] }],
                           "chat"?: { "roles": [role], "tools"?: [tool] } } }
              Any string of `server` may name an org secret as ${NAME}. `tools` empty: every tool;
              a tool is the server's name of it (`query_loki_logs`): the board makes
              Claude Code's `mcp__<name>__<tool>` of it in `Connections.tools`.
Connection  { "name", "title", "description", "template": string | null, "enabled",
              "kind": "http" | "stdio", "body": ConnectionBody, "secrets": [name],
              "health": "unknown" | "checking" | "ok" | "failed", "health_message": string | null,
              "checked_at": time | null, "tools": [{ "name", "description" }] | null,
              "routines": [name] (the routines that name it), "updated_by", "updated_at" }
Connections { "servers": { name: server (its ${NAME}s kept) }, "tools": [Claude Code tool name],
              "env": { NAME: value }, "notes": [{ "name", "title", "description", "tools" }] }
```

- **In a lease.** A job's lease carries the connections granted to its station's kind, a chat
  turn's those granted to its owner's role (their tools also in the turn's `tools`), a routine
  task's those it names, a `connection_check`'s the one it checks. Each is left out when it is
  off, a secret it names cannot be opened (missing, not marked, another key; the item's or
  routine's project secret wins over the org's), or it is a command and the lease did not say
  `"mcp_commands": true`. `env` is for the MCP config only, never the agent's environment; the
  runner takes its values out of what the run reports.
- **A command's check**, on the task token: `POST /runner/tasks/{id}/catalog` `{ "tools": [{
  "name", "description" }] }` → `{ "tools": int }`, then `POST …/finish`. A task that ends
  without a catalog fails the check with its cause.

### Decisions

- **What a station asks.** An `artifact/v3` may carry `decisions`: what the run needs staff to
  choose, each with its options and the one the station recommends. On a `needs_human`
  artifact they are *blocking*; on a passing plan or spec they are *open*. Any other verdict
  carrying them is refused. The board keeps one row per decision when it accepts the artifact
  (timeline `decision_asked`).
- **Staff only.** Only staff see decisions (`Item.decisions`, `decisions_open`,
  `GET /orgs/{key}/decisions`, the `decision_*` timeline entries, an artifact's `decisions`)
  and answer them. A reporter or tester sees none of it: the list and the answer are 403 for
  them, and an item they may not see is 404.
- **Answering** (`POST /items/{key}/decisions/{id}/answer`, timeline `decision_answered`).
  When the last open blocking decision of an artifact is answered, its station is queued again
  at once, as a send back (`sent_back`) with the feedback
  `Decisions:\n- <question> → <answer> (<note>)`, one line per decision of that artifact
  (the note only when given). Nothing is queued when the station no longer runs where the item
  stands, or a link holds its build; the answers stand. An open decision of an approved plan or
  spec only has to be answered before the approval.
- **A new run drops them.** Queuing a new run of a station on the item (a send back, a run, the
  rerun after answers) sets that station's open decisions on the item to `dropped`.
- **The next stations read the answers.** Every job carries the item's answered decisions, a
  part's parent's included, oldest answer first (`job/v3` `decisions`); the runner's prompt
  lists them under "Decisions made".
- **Lessons.** `lesson: true` proposes a lesson for the station that asked (status
  `proposed`, timeline `lesson_proposed`): `When asked "<question>", choose: <answer>.`, then
  the note. Staff accept or reject it like any other.
- **The sort's.** A passing sort asks an open decision for each label group it is
  unsure of. It waits for nothing; answering it sets the label as staff ("Sort").
- **Parts.** A decision belongs to the item or part its station ran on: a part's build asks on
  the part (`GET /items/SB-11.1`, answered at `/items/SB-11.1/decisions/{id}/answer`), and the
  org's list names the part's key.

### Epics

- **What an epic is.** An item of kind `epic`, filed by staff in one project, with a title and a
  body (the goal, the scope, what "done" means). It takes a number from the org's sequence
  (`SB-25`), runs **no stations** (no job is ever queued for it, a runner never leases one,
  insights and the cap never count it), has no conversation, no contract, no thinking and no
  links, and stands in no column. The forge ignores its key. Asking it for anything a column
  needs (a station, a send back, a claim, a message, a contract, a blocker) is 422.
- **State.** `open` until every member is closed, then `done`: derived on every read; an epic
  with no members is open. `wont_do` is stored: staff close it by hand with a reason
  (`moves` `close`, offered while it is not won't do, done included), and reopen it by hand
  (`moves` `open`). A done epic reopens by itself when a member reopens or an open member is
  added (`epic_reopened` with `because`); a closed member added keeps it done. Closing an epic
  leaves its members as they are.
- **Membership.** `PUT /items/{key}/epic`. Every broken rule is a 422 whose `details` lists
  them, in this order: the target is not an epic; the item is an epic (no nesting); the item is
  a part (its item joins instead); it already belongs to another epic (give a `reason` to move
  it, or take it out first); it is in another org, or in another project (the epic's members
  are its project's); it is in another space than an epic that has one (a space's epic holds
  that space's items and internal ones); the epic is closed as won't do (reopen it
  first). An epic of an org the
  caller is not staff in is "no item … in this org", never revealed. Adding and removing are
  events on both timelines, with who and when.
- **Order.** Members use blockers (`block`/`unblock`) between themselves; the epic's `members`
  carry each one's `waits`, and the apps draw the graph from those that name another member.
  An epic itself waits for nothing and holds nothing.
- **Board order.** `members` (and `job/v3` `epic.members`) are by column, plan to close, then
  newest first within a column, as the list orders items.
- **Space.** An epic is internal, or in one space: filed with a `space_id`, or set
  with `PUT /items/{key}/space`. That endpoint, for any item, refuses with every problem listed,
  in this order: the item is a part (a part is in its item's space; set the item's); it belongs
  to an epic in another space and the new space is not internal; it is an epic and members are
  in another space than the new one (one line per member). Making an item internal breaks none
  but the first.
- **Visibility.** Staff see every epic. An internal epic is staff only: to a reporter or tester
  `GET /items/<epic>` and its moves are 404 `not_found`, it is absent from their lists, and a
  member they see has `epic: null`. An epic in their space they read: it is in their
  list, its `members` are the members they see (never an internal one), its `progress` and
  `state` are derived from those alone, and a member they see carries `epic`. They change
  nothing on it: moves and membership are 403, a message is 422 as for anyone, and its `moves`
  are empty. `?epic=` is 403 for them either way. On their timelines `epic_added` and
  `epic_removed` show only when they see both the epic and the member, `epic_closed` and a
  by-hand `epic_reopened` show on an epic they read, and `space` never shows.
- **On the board.** Each reader chooses per epic whether its members stand in the
  columns (the default) or stay grouped on its card: `ItemSummary.in_columns`, set with
  `PUT /me/epic-board` `{ "in_columns": { "SB-25": false } }` (1 to 200 keys; every key must be
  an epic the caller reads, else 422 listing each bad key as `"<key>: no epic you can read"`, in
  the order sent, and nothing is stored). It is a view preference: no timeline entry, no event.
  The apps filter the board to one epic (`?epic=SB-25` in their address) or to items in no
  epic from the list they hold, and colour each epic by its key's number modulo six slots.
- **Jobs.** Every job on a member carries the epic in `job/v3` `epic`: `{ key, title, goal,
  members: [{ key, title, state }] }`, `goal` being the epic's body and `members` the other
  members; a job on an item in a space lists only that space's members. A part's job
  carries its item's epic. The runner's prompt shows it under "## Epic".

### Follow-ups

- **Why.** A shipped item is never reopened: Ship's only move is Close, Close is terminal. A
  problem found once it shipped is a new bug that points at it, its origin.
- **When.** `POST /items/{key}/follow-ups` while the item is in Ship or closed as done; `Item`
  `can_follow_up` says so for the caller. Every broken rule is a 422 whose `details` lists them,
  in this order: the item is an epic (report it on the member it is about); it is a part
  (report it on its item); it is not in Ship or closed as done (in Test the tester fails it
  back to Build; earlier, say it in its conversation), or it was closed as won't do (nothing of
  it shipped).
- **What it is.** A `bug` filed by the caller, in the origin's project and space (internal for
  an internal origin), with `follows_up_id` set: one origin per item. It joins the origin's
  epic unless staff closed that as won't do. Staff may later change it as any item; it keeps
  its origin.
- **Visibility.** Who may not see the origin gets 404. `follows_up` and `follow_ups` list only
  what the caller sees, and a reporter's or tester's timeline shows `follow_up` only when they
  see both ends: staff moving a follow-up to another space hides each end from the other's
  space.
- **Jobs.** Every job on a follow-up (a part's item's for a part) carries `job/v3`
  `follows_up`: `{ key, title, state, outcome?, released_version?, links: [Link],
  spec_summary? }`, the origin's and its parts' `pull_request` and `release` links and the
  summary of the spec staff approved it on; none when the origin is in another space than the
  follow-up. The runner's prompt shows it under "## Follows up" and asks the station to judge
  whether the problem is a regression of what shipped or a new one, and to start from what
  shipped.

### Duplicates

- **Every report is an item.** Filing never refuses one as a duplicate; triage decides, after
  asking the reporter whether it is the same as the related item, by its title.
- **The ruling.** A triage's `artifact/v3` names `duplicate_of`, one of its job's `related`
  items, with verdict `fail` (it is one) or `needs_human` (staff decide). Staff rule with
  `PUT /items/{key}/duplicate-of`. Either way an original that is itself a duplicate stands for
  its own original, so the link is one hop, and the duplicates of an item that becomes one
  follow it to its original.
- **By the original's standing.** Open (Ship included) or closed as won't do, with `fail` or by
  staff: the item moves to Close as won't do with `duplicate_of_id` set, no close station runs,
  `duplicate` goes on both timelines, and the item's conversation gets the assistant's line
  ("Closed as a duplicate of SB-4: …", or the won't do ruling and its reason). Closed as done:
  never closed; the item follows the original up (`follows_up`) unless it already follows an
  item up, `follow_up` with `possible_regression` goes on both timelines, and the original's
  conversation says `<key> reports what may be a regression of this after release <tag>`.
  `needs_human` with an original not closed as done: `duplicate_suspected`, staff only.
- **Evidence.** The original's conversation gets one note in the duplicate reporter's name:
  `Also reported as <key>: <title>`, the report, its captured context, the triage's summary,
  and up to ten files the reporter put in the duplicate's conversation. Only when the original
  is internal or in the duplicate's space; otherwise only staff see the link.
- **Updates.** When the original moves to Ship or closes, each duplicate's conversation gets the
  assistant's line: fixed and waiting for its release; released in `<tag>`; done; closed and
  not to be done. Where the duplicate's readers may not see the original, no line names its
  key or title, and `Item.duplicate_of` gives `key` and `title` as `null`.
- **Outside the space.** After each triage that does not close the item (any verdict but
  `error`), the board searches the org's items outside the item's space (the internal ones for
  a space's item, the spaces' ones for an internal item) by meaning, at a similarity of 0.85 or
  more (nothing without a vector), and
  asks staff an open, non-blocking decision on the triage's artifact for each of the best two
  not asked before (key `duplicate-of-<key>`; a dropped one is asked again): "SB-9 may
  duplicate SB-4 (internal): <title>. Is it the same problem?", options "Same problem: close
  SB-9 as its duplicate" (as the `PUT`) and "Different problem" (nothing). It proposes no
  lesson (422 with `lesson`). A station's own blocking decisions rerun it once they are
  answered, whatever board decisions stay open.

### Parts

- **Parts are rows.** A part's key is its item's key and its number, `SB-11.1`; it never takes
  a number from the org's counter, so the next item is still `SB-12`. Lists show items only;
  the parent's `parts` are its rows. A part keeps its own state, pull request, build, check and
  review, and `GET /items/SB-11.1` reads it. Its branch is `thrum/sb-11.1` (a part filed by an earlier version keeps the one it was built on, `cairn/sb-14`, and one filed by an earlier version `cairn/sb-11.1`); the job says it (`item.branch`).
- **Stacks.** A `stack` wait between two parts in one repository holds the upper part's build
  until the lower part's build passed; its job's repository `base` is then the lower part's
  branch, until that part is merged. In another repository a stack holds nothing. A part stacks
  on at most one part of its repository. Each part's job carries its place in its repository's
  stack (`part_of.stack`, `{ index, size }`) for its pull request's title, `[api 1/2]`.
- **Merging a stack.** When a part is merged (the webhook, or the history sync), the board
  points the open pull request of the part stacked on it at the repository's default branch:
  `PATCH /repos/{owner}/{name}/pulls/{n}` with `THRUM_GITHUB_WRITE_TOKEN`, else the board's
  `THRUM_GITHUB_TOKEN`, at `THRUM_GITHUB_API`. Without a token, or when GitHub refuses, the
  part's timeline says so (`retarget_skipped`, `retarget_failed`). Merge a stack bottom up, with
  merge commits.
- **Behind.** New commits on a part's pull request (`synchronize`, or a new head the sync reads)
  make the parts stacked on it that were built `behind`; their next build merges the lower
  branch in (`part_of.behind` in its job), and passing clears it.
- **Without a webhook.** The history sync acts on what changed since its last read of a pull
  request linked to an item or part: merged moves it to Test, closed unmerged or back to draft
  to Build, ready for review to Review, a new head runs a check that held. Reading the same
  state again does nothing.

- **The parent follows its parts.** It moves to Test when every open part is merged (in Test,
  Ship or done); the verify station then runs on the parent. It goes back to Build when a part
  goes back to work, and to Close as done when it shipped and every part is done.
- **What people may still do with a parent.** The forge never moves it. A tester passes it
  (Ship) or fails it (Build, where it waits until staff send a part back or add one), and staff
  may close it. Closing it closes its open parts; shipping it moves its parts in Test to Ship.
- **Which stations run where.** Build, check and review run on parts, never on a parent with
  parts. Verify, release and close run on the parent, never on a part.
- **What a link waits for.** `stack`: the blocker's build passed (in its repository); `merged`:
  the blocker is in Test, Ship or done; `verified`: in Ship or done; `released`: done.
- **What a part reads.** A job on a part reads its parent's conversation and artifacts, and
  carries `item.part_of`. A job on a parent carries `item.parts`. A job on an item that waits
  carries `item.blocked_by`.
- **How the forge finds a part.** A `pull_request` event also moves the items that link that
  pull request, so a build's branch (`thrum/sb-11.1`) needs no key the case-exact scan reads.

### Thinking

- **The chain.** A passing `artifact/v3` may carry `next`: it is kept for the next station of
  triage → plan → spec → build → check → review → verify → release → close that the workflow
  runs, on the part for build, check and review, on the item for the others. A spec's
  `parts[].thinking` is kept on each part for its build; its `next` is the fallback, and staff's
  override of the item's build carries over to every part (by hand too).
- **What a run gets.** Staff's override (`PUT /items/{key}/thinking`), not capped; else the
  ask, capped by the step (`low < medium < high < xhigh < max`; `haiku < sonnet < opus` by
  family; a model of no known family is neither chosen nor capped, the step's applies); else
  the sort's choice, capped by the step; else the step's own. The job's
  `station.chosen_by` and `station.capped` say which. Reruns and send backs keep the choice
  until something replaces it.

### Sort

- **The sort file** (`GET|PUT /orgs/{key}/sort`, staff only, a new version per save; `thrumctl
  sort show|set`). An org without one is never sorted. Parsing is strict; every problem is
  listed in one 422. `docs/examples/sort-example.json` is SB's.

  ```
  SortFile   { "model"?: string (default "typesafe/jev-1.13"),
               "threshold"?: number (0 < t ≤ 1, default 0.85),
               "labels"?: [{ "name": kebab-case, "instructions", "threshold"?,
                             "options": [{ "label": a label or "none", "criteria" }] (2–24) }] (at most 10),
               "priority"?: { "instructions", "criteria": { "urgent", "high", "normal", "low" } },
               "thinking"?: { "instructions",
                              "complexity": [{ "level", "criteria",
                                               "stations"?: { plan|spec|build|review: { "model"?, "effort"? } } }] (2–24, simplest first) },
               "tuner_model"?: string (default "anthropic/claude-sonnet-5.5"),
               "tuning"?: bool (false: examples are kept, the file is never tuned),
               "timeout_seconds"?: int (1–60, default 20: how long a sort waits for Jev),
               "tuner_timeout_seconds"?: int (10–600, default 180: how long a tuning
                                         run waits for its drafting call) }
  ```

  A label belongs to one group; `none` sets no label. The file asks at least one of the three.
- **One run, one request, one artifact.** The board asks Jev on OpenRouter's Decisions API
  (`THRUM_OPENROUTER_API`, default `https://openrouter.ai/api/alpha/decisions`) with the key
  `THRUM_OPENROUTER_KEY` (an org secret, else the host's; never delivered to a station). One
  `choice` per label group (`label-<name>`) and for `priority`, one `score` for `complexity`.
  The state is the item's title, kind, body (first 6 000 characters), contract, the
  conversation since the last passing sort (last 6 000 characters), labels and priority. The
  board writes a job already done and its `artifact/v3`: station `sort`, runner
  `{ "kind": "board", "id": "board" }`, model the file's, cost OpenRouter's `usage.cost`, body
  `## Answers` (every question with its answer, confidence and probabilities) and `## Applied`.
  No whole answer within the file's `timeout_seconds` (default 20), a refusal, or no key:
  verdict `error`, the body names the cause and never the key; nothing changes.
- **What it sets.** A label group's answer at or above its threshold replaces the label an
  earlier sort set in that group (`none`: removes it); below it, an open decision `<group>`
  with the two likeliest labels (their probability as the `effect`, the first recommended,
  `other` allowed). A new passing sort drops the last one's open decisions. The priority is
  asked only once a triage artifact of the item has passed, and set directly. The complexity's
  level sets `thinking.sort` of plan, spec, build and review (`chosen_by: "sort"`, below an
  artifact's ask, capped by the step). A change is the usual timeline entry with `"by":
  "sort"`; no change, no entry.
- **Pinned.** The sort never changes a priority whose latest `priority` entry is a person's, a
  label group a person added or removed a label of (or answered the decision of), or a
  station's thinking staff chose; it does not ask about them. Filing with a priority or labels
  pins them.
- **When.** After an item is filed, outside the filing's transaction (the triage starts at
  once). Before a plan, spec, build or review job can be leased: the job waits for its item's
  sort at most the file's `timeout_seconds` + 10 s (30 s by default), then goes with what the
  item has (`/runner/lease` and the GitHub dispatch
  skip it meanwhile). By hand: `POST /items/{key}/sort`, `thrumctl sort run SB-12`. Epics and
  parts are never sorted; a part's jobs read its parent's sort.
- **Staff only.** Sort artifacts, their decisions and the `by: "sort"` entries; a reporter or
  tester sees none (an artifact is 404 to them).
- **Answering its decision** sets the chosen label, or one's own text when it is a valid label
  (`none` sets none), as staff, and removes the group's other labels. `lesson: true` is 422:
  the answer is kept as an example instead.
- **The run's `state.json`.** A passing sort's artifact carries a file `state.json`:
  `{ "sort_version", "model", "state" (what Jev read), "answers": { "label:<group>" | "priority"
  | "complexity": { "answer" (an option; a level's name), "confidence", "probabilities" } } }`.

### Sort tuning

- **Examples.** The board keeps one example per item and question (`label:<group>`,
  `priority`, `complexity`; the latest wins), staff only, from the sort run that answered it:
  - `corrected`: a person changed a label in a group the sort had labelled, a priority whose
    latest change was the sort's, or a station's thinking the sort chose (the truth is the
    complexity level whose tier gives that model and effort; none: the raw choice, which the
    replay leaves out);
  - `answered`: staff answered a sort's decision;
  - `confirmed`: the item closed as done still holding a mark the sort set (never replaces a
    `corrected` or `answered` example).
- **A tuning run** starts once an org whose sort file does not say `"tuning": false` has 10
  `corrected` or `answered` examples newer than its last proposal, at most once a day (the
  board's background tick), or by hand (`POST /orgs/{key}/sort/tune`, `thrumctl sort tune
  ORG`). The board calls `tuner_model` on OpenRouter's chat completions
  (`THRUM_OPENROUTER_CHAT_API`, default `https://openrouter.ai/api/v1/chat/completions`,
  structured output, waiting at most the file's `tuner_timeout_seconds`) with the current file, every `corrected` and `answered` example (item
  text trimmed to 2 000 characters, Jev's probabilities, the truth) and the count of
  `confirmed` ones per question. The draft may change only instructions, criteria and
  thresholds: another model, tuner, `tuning`, timeout, group, label, level or tier is refused with
  every problem named, the call is retried once, and then the run fails.
- **The replay** asks Jev each example's own question with the current file and with the
  draft: every `corrected` and `answered` example and up to 200 `confirmed` ones (newest first,
  taken in turn per question). A label is auto-set at its group's threshold; priority and
  complexity always are. The draft becomes a proposal only when its agreement over all
  examples is higher and it breaks no more `confirmed` examples than the `corrected` ones it
  fixes; otherwise the run ends `no_better`. Any failed call fails the run.
- **Every run** is a `sort_tuned` org event with its cost (drafting and replay, micro-dollars).
- **Proposals** wait for staff (`open_proposals` on `Sort`); accepting writes the next sort
  file version (edited or not); saving the sort file any other way makes open ones `stale`.
  Nothing changes by itself.

### Formats v2 and v3

`artifact/v3` and `job/v3` (`schemas/*.v3.json`) sit beside the frozen `v2` files; both
versions parse strictly, by their `schema`, and a `v2` document never carries a `v3` field.

- **Part keys.** A part's key is its item's key and its number, `SB-11.1`; `v3` documents carry
  it wherever a key appears (`item`, `part_of`, `parts`, `blocked_by`, `related`). `v2` keys are
  plain.
- **`artifact/v3`.** `next: { model?, effort? }`, on a passing artifact only: what it asks of the
  next station on the item. A spec's `parts[].after` is `[{ part, wait }]`, `wait` being `stack`
  (the default) or `merged`; `parts[].thinking: { model?, effort? }` is that part's build. A
  `v2` part's `after: [int]` reads as `merged` waits. `decisions: [{ id, question, why?,
  options: [{ label, effect?, recommended? }], other? }]`: `id` kebab-case and
  unique in the artifact, every text non-empty, 1 to 6 options and at least 2 unless `other`
  (default `true`) allows an answer of one's own, at most one recommended, at most 10
  decisions; only on a `needs_human` artifact or a passing plan or spec. `findings: [Finding]`, a review's only, at most 100: a passing review lists no blocking or major one, a
  failing one that lists findings at least one. `duplicate_of: item key`, a
  triage's only, with verdict `fail` or `needs_human`, never a part's key, and one of the
  job's `related` items (a mismatch: refused).
  `station.kind` may be `sort` and `runner.kind` `board`, together only: the board writes a
  sort's artifact itself. `v2` names neither, and no `v2` workflow places `sort`.
- **`job/v3`.** A repository's `base` (the branch to build on and target); `item.branch` (the
  branch the build commits to); `part_of.stack`, `parts[].stack` and `siblings[].stack`
  (`{ index, size }`, a part's place in its repository's stack) and `part_of.behind`;
  `blocked_by[].until` may be `stack`; `station.chosen_by` (`step`, `artifact`, `sort`, `staff`) and
  `station.capped` (an artifact asked above the step); `decisions: [{ station, question,
  answer, note? }]`, the item's answered decisions, oldest first; `epic: { key, title,
  goal, members: [{ key, title, state }] }`, the epic the item (a part's item) belongs to, with
  its other members; `follows_up: { key, title, state, outcome?, released_version?,
  links, spec_summary? }`, the shipped item a follow-up points at; `auto_fix:
  { rounds, max_rounds }` on a review job in a project with `auto_fix`.
- **Today.** The board hands out `job/v3` (a job queued before stays `job/v2`) and accepts
  `artifact/v2` and `artifact/v3`; the runner and `thrumctl` answer in the job's version and
  build on `item.branch` when it is given.
