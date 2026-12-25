# thrum HTTP API (v1)

Base path `/api/v1`. JSON in and out (`Content-Type: application/json`), except file
uploads and downloads. Times are RFC 3339 in UTC. Money is integer micro-dollars
(`*_usd_micros`, 1 USD = 1 000 000). States, actor kinds, station kinds and verdicts use the
snake_case names of `schemas/workflow.v1.json` and `schemas/artifact.v1.json`.

## Errors

Every error is

```json
{ "error": "not_found", "message": "item AC-12 not found", "details": [] }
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
| POST | `/auth/login` | `{ "email", "password", "cookie"?, "phone"? }` | `{ "token", "user": User }`, or `{ "user" }` with `"cookie": true`, or `PhoneSignedIn` with `"phone": "<name>"` (the native app; at most 60 characters, never with `cookie`: 400), or `MfaNeeded` on an account with a second factor. 401 is the same for a wrong password and an unknown address; 429 `too_many_attempts` with `Retry-After` while the address waits, known or not |
| POST | `/auth/mfa` | `{ "ticket", "code" }` (TOTP or recovery code) or `{ "ticket", "passkey": PublicKeyCredential }` | as `/auth/login` |
| POST | `/auth/mfa/passkey` | `{ "ticket" }` | `{ "options": RequestChallengeResponse }`, for `navigator.credentials.get`; 409 when the account has no passkey or the board has no `THRUM_PUBLIC_URL` |
| POST | `/auth/exchange` | `{ "code", "cookie"? }` — the one-time code a product handoff returned | as `/auth/login`, never `MfaNeeded`: only accounts with nothing else can have a code |
| POST | `/auth/logout` | — | 204; the session ends and its cookie is cleared |
| POST | `/auth/device` | `{ "name"?, "pairing"? }` (at most 60 characters; `thrumctl` when empty, `phone` with a pairing) | `DeviceGrant`. With `pairing`, the secret a phone read from its person's QR code: 404 for one unknown, expired or used, and wrong ones from one address wait after ten (429). 429 while the address holds five open grants |
| POST | `/auth/device/token` | `{ "device_code" }` | `{ "token", "user": User }` once approved, once, or `PhoneSignedIn` for a grant that came with a pairing; 400 `authorization_pending` until then, 400 `slow_down` when asked within the interval, 403 `access_denied` once denied, 401 for a grant that expired, was collected, or ended with its person's sessions |
| POST | `/auth/refresh` | `{ "refresh_token" }` | `{ "token", "refresh_token", "expires_in" }`: a phone session's next pair; the pair in hand stops. 401 for a token no live session knows; a refresh token already turned in ends its session (401, and `refresh_reused` on the account's record), except the one the latest refresh replaced, sent again within 30 seconds before the new pair was used |
| GET | `/auth/device/{code}` | — | `DeviceRequest`; the code as typed, any case, with or without the dash. 404 for one that expired or was decided, and for a phone's request made with someone else's pairing |
| POST | `/auth/device/{code}/approve` | `Confirm` | 204: the terminal gets a device session on its next ask, a phone a phone session. Takes the password, and `code` as `Confirm` does. A phone's request made with a pairing is its person's alone to approve or deny: 404 for anyone else |
| POST | `/auth/device/{code}/deny` | — | 204: the terminal is told so |
| POST | `/auth/oauth/register` | `{ "redirect_uris": [string], "client_name"?, "token_endpoint_auth_method"?, "grant_types"?, "response_types"? }` (RFC 7591; other metadata is ignored) | 201 `{ "client_id", "client_id_issued_at", "client_name", "redirect_uris", "token_endpoint_auth_method": "none", "grant_types": ["authorization_code"], "response_types": ["code"] }`. One to five redirect URIs, each `https` or `http` to `localhost`, `127.0.0.1` or `[::1]`, without a fragment, else 400 `invalid_redirect_uri`; a client with a secret, or without `authorization_code` or `code`, is 400 `invalid_client_metadata`; `client_name` at most 60 characters, `MCP client` when empty. 429 after twenty from one address in an hour |
| GET | `/auth/oauth/authorize` | query `response_type=code`, `client_id`, `redirect_uri` (optional with one registered), `state`?, `code_challenge`, `code_challenge_method=S256` | 303 to the app's `/#/connect?request=<id>`, where the person decides within ten minutes. An unknown client or redirect URI is 400 and sends the browser nowhere; anything else wrong sends it back to the redirect URI with `error` (`unsupported_response_type`, `invalid_request` without PKCE S256, `temporarily_unavailable` while the address holds ten open requests) and `state` |
| POST | `/auth/oauth/token` | form: `grant_type=authorization_code`, `code`, `client_id`, `code_verifier`, `redirect_uri`? | `{ "access_token", "token_type": "Bearer", "expires_in" }`: an MCP client's session, once. A code is good for one try within 60 seconds of approval: the wrong client, redirect URI or verifier spends it, all 400 `invalid_grant`, as does an account disabled or whose password changed since; another grant is 400 `unsupported_grant_type` |
| GET | `/auth/oauth/requests/{id}` | — | `ConnectRequest`. 404 for one that expired or was decided |
| POST | `/auth/oauth/requests/{id}/approve` | `Confirm` | `{ "redirect_uri" }`: where to send the browser, with `code` and `state`. Takes the password, and `code` as `Confirm` does |
| POST | `/auth/oauth/requests/{id}/deny` | — | `{ "redirect_uri" }`: where to send the browser, with `error=access_denied` and `state` |
| GET | `/me` | — | `{ "user": User, "memberships": [Membership] }` |
| POST | `/me/password` | `{ "current_password", "new_password", "code"? }` | `{ "token"?, "refresh_token"?, "expires_in"? }`: every other session ends, and this one gets a new token, in the answer for a bearer caller or in the cookie, and on a phone session a new refresh token too (the old one is dead). Replace what you hold. The new password is judged first, so a refused one spends no code. 403 `forbidden` on a wrong password, 403 `factor_required` when a code is needed, 409 for an account with no password, 422 lists each problem with the new one |
| GET | `/me/sessions` | — | `[Session]`, newest first |
| DELETE | `/me/sessions` | — | 204: every session but this one ends |
| DELETE | `/me/sessions/{id}` | — | 204; 404 for one that is not the caller's |
| GET | `/me/auth-events` | — | `[AuthEvent]`, the latest 50 |
| POST | `/me/pairings` | — | `NewPairing`: a code for a phone to scan, for ten minutes. 429 while the caller holds five open ones |
| GET | `/me/pairings/{id}` | — | `Pairing`: whether a phone asked with it, and what it is. 404 for another person's, or one that expired |
| GET | `/me/mfa` | — | `MfaStatus` |
| POST | `/me/mfa/totp` | `Confirm` | `{ "secret", "uri", "qr": [string] }`: a seed to add to an authenticator, base32; `uri` is `otpauth://`; `qr` is the QR code of `uri`, one string of `0` and `1` per row, to draw locally. 409 when the account has TOTP, or the board has no `THRUM_SECRETS_KEY` |
| POST | `/me/mfa/totp/confirm` | `{ "code" }` | `{ "recovery_codes": [string] \| null, "token"? }`: TOTP is on, every other session ends and this one gets a new token. Codes come with the first factor, shown once. 422 on a wrong code; a seed waits 15 minutes |
| POST | `/me/mfa/totp/remove` | `Confirm` | 204; every other session ends |
| POST | `/me/mfa/recovery-codes` | `Confirm` | `{ "recovery_codes": [string], "token"? }`: ten new ones, shown once; the old ones stop, every other session ends and this one gets a new token |
| POST | `/me/mfa/passkeys/options` | `Confirm` | `{ "options": CreationChallengeResponse }`, for `navigator.credentials.create`; 409 without `THRUM_PUBLIC_URL` |
| POST | `/me/mfa/passkeys` | `{ "name", "credential": RegisterPublicKeyCredential }` | `{ "id", "name", "recovery_codes": [string] \| null, "token"? }`; every other session ends and this one gets a new token; 422 when the browser's answer is refused |
| POST | `/me/mfa/passkeys/{id}/remove` | `Confirm` | 204; every other session ends |
| GET, PUT | `/me/board` | `{ "flat": bool }` | `{ "flat": bool }` — the caller's own choice for the whole board: flat, every epic's members are cards in their columns and the apps draw no epics lane; `false` until they choose. Any other field is 422 |
| PUT | `/me/epic-board` | `{ "in_columns": { "<epic key>": bool } }`, 1–200 keys | `{ "in_columns": { "<epic key>": bool } }` — the caller's own board choice per epic |

```
User        { "id": uuid, "email": string, "name": string, "is_admin": bool }
MfaNeeded   { "mfa_required": true, "ticket": string,
              "methods": ["passkey" | "totp" | "recovery_code"] }   // five minutes, once
Confirm     { "password": string, "code"?: string }
Session     { "id": uuid, "created_at", "last_seen_at", "expires_at", "ip": string | null,
              "user_agent": string | null, "current": bool,
              "kind": "sign_in" | "device" | "mcp" | "phone",
              "name": string | null }   // name: a device's, an MCP client's or a phone's
PhoneSignedIn { "token": string,          // the access token, for `expires_in` seconds (900)
                "refresh_token": string,  // trades for the next pair at /auth/refresh
                "expires_in": int, "user": User }
NewPairing  { "id": uuid,
              "payload": string,   // the QR code's text: {"thrum":"pair","board":url,"pairing":secret}
              "qr": [string],      // the QR code of `payload`, one string of 0 and 1 per row
              "expires_at", "expires_in": 600 }
Pairing     { "id": uuid, "status": "waiting" | "asked" | "approved" | "denied", "expires_at",
              "request": DeviceRequest | null }   // the phone's, while `asked`
DeviceGrant { "device_code": string,   // only the terminal holds it
              "user_code": string,     // "BCDF-GHJK", for the person to compare
              "verification_uri": string | null,            // the app's /#/device, with THRUM_PUBLIC_URL
              "verification_uri_complete": string | null,   // the same, ?code=BCDFGHJK
              "expires_in": 600, "interval": 5 }            // seconds
DeviceRequest { "user_code": string, "name": string, "ip": string | null,
                "user_agent": string | null, "created_at", "expires_at" }
ConnectRequest { "id": uuid, "client_name": string,   // the client's own word
                 "redirect_uri": string, "ip": string | null,
                 "user_agent": string | null, "created_at", "expires_at" }
AuthEvent   { "kind": "signed_in" | "sign_in_failed" | "signed_out" | "password_changed"
                      | "session_ended" | "sessions_ended" | "factor_failed" | "totp_enabled"
                      | "totp_removed" | "passkey_added" | "passkey_removed"
                      | "recovery_code_used" | "recovery_codes_renewed" | "membership_ended"
                      | "password_reset" | "factors_reset" | "account_disabled" | "admin_revoked"
                      | "device_approved" | "device_denied" | "mcp_approved" | "mcp_denied"
                      | "refresh_reused",
              "ip": string | null, "user_agent": string | null, "at" }
MfaStatus   { "has_password": bool,   // false: arrived by handoff; nothing here can be changed
              "totp": bool, "passkeys": [{ "id", "name", "created_at", "last_used_at" }],
              "recovery_codes": int,   // how many are left
              "totp_available": bool, "passkeys_available": bool }
Membership  { "org": string (key), "role": "reporter" | "tester" | "staff",
              "space": Space | null }
Space       { "id": uuid, "name": string, "external_id": string | null }
SavedView   { "id": uuid, "name": string, "filter": { "<key>": string }, "shared": bool,
              "position": int, "updated_at": time }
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
`/me/password`, `/me/sessions…`, `/me/auth-events`, `/me/mfa…`, `/me/pairings…`, `/auth/device/{code}…`,
`/auth/oauth/requests/…`, and to
`POST` on `/orgs/{key}/members`, `/orgs/{key}/runners`, `/orgs/{key}/runners/{id}/token`,
`/orgs/{key}/webhook-secret/…`, `/orgs/{key}/handoff-secret/…` and `/orgs/{key}/github/connect`.
Everything else it does as its person. What ends a person's sessions ends it too, and an approved
grant not yet collected with it.

**A phone** signs in by scanning a pairing: the person, signed in to the web app, makes
one (`POST /me/pairings`) and shows `qr`; the phone reads `board` and `pairing` from it, asks
`/auth/device` with `{ "name", "pairing" }`, shows `user_code`, and polls as a terminal does. The page
watches `GET /me/pairings/{id}` and approves the request in it with `Confirm` at
`/auth/device/{code}/approve`, or denies it. The QR code holds no credential: the secret only lets a
phone ask, once, within ten minutes, and only the pairing's person can see or decide what asked. The
phone gets a **phone session**: an access token taken for 15 minutes and a refresh token that buys the
next pair at `/auth/refresh`, both turned over every time. A refresh token turned in and presented
again ends the session. The session ends 90 days after its last use or refresh and a year after it
began (`THRUM_PHONE_IDLE_DAYS`, `THRUM_PHONE_MAX_DAYS`); it is as wide as a browser's, is listed with
the phone's name, and ends as any session does. `/auth/logout` with an access token that ran out still
ends it. The native app signing in by hand sends `"phone": "<name>"` to `/auth/login` for the same.

**An MCP client** (Claude Code, claude.ai) signs in by OAuth 2.1 and uses the board through
[`/mcp`](#mcp): it finds the board's metadata, registers itself, sends its person's browser to
`/auth/oauth/authorize`, and exchanges the code it gets back with its PKCE verifier. The person,
signed in to the app, approves it on the `/#/connect` page with `Confirm`, which shows the client's
name and where it sends them back. The code is the one secret that travels in a URL, as OAuth has
it: good once, for 60 seconds, and only with the verifier, which never leaves the client. The token
is an **MCP session**: it lives and is narrowed as a device session, `/me/sessions` lists it with
the client's name, and it is 401 everywhere but `/mcp`. There is no refresh token: when it ends,
the client signs in again.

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
| PATCH | `/orgs/{key}` | staff | `{ "name"?, "triage_idle_seconds"?: int \| null, "closed_days"?: int \| null }` | `Org`. `name` renames it (not blank). `triage_idle_seconds`: how long the triage conversation waits for a person's next message before the item waits in Needs info, 60 to 86 400; `null` returns to the board's default, the host's `THRUM_CHAT_IDLE_SECONDS` (600 unless set); an absent field is unchanged. `closed_days`: how many days a closed item stays on the board before the apps leave it out, 1 to 365; `null` returns to the board's default, the host's `THRUM_BOARD_CLOSED_DAYS` (14 unless set). 422 lists every problem and changes nothing |
| PUT | `/orgs/{key}/workflow` | staff | a `workflow/v2` document | `OrgDetail`; 422 lists every workflow error |
| GET | `/orgs/{key}/changes` | member | query `seen` (the count last seen), `wait` (seconds, at most 30) | `{ "version": int }`: the org's change count, at once when `seen` is absent or older, else when the next change arrives (an item moved, a station queued, started or finished, a message). A board reads its cards again whenever it moves |
| GET | `/workflows/standard` | any | — | the standard `workflow/v2` (`Workflow::standard()`), to reset an org to it, or to add the moves an org's lacks (`thrumctl workflow add-standard-moves`) |
| POST | `/orgs/{key}/files?name=…&media_type=…` | member | the raw bytes (≤ 20 MB) | `FileRef { "name", "media_type", "sha256", "bytes" }`. Pictures (png, jpeg, gif, webp), PDF and plain text only (422 otherwise). A message or a new item then names it; only its uploader may |
| GET, POST | `/orgs/{key}/spaces` | staff | `{ "name", "external_id"? }` | `[Space]` / `Space` |
| DELETE | `/orgs/{key}/spaces/{id}` | staff | — | 204; its items become internal. 409 while a member belongs to it |
| GET | `/orgs/{key}/views` | member | — | `[SavedView]`: for staff the org's shared views first, then the caller's own, each by `position` |
| POST | `/orgs/{key}/views` | member | `{ "name", "filter": { "<key>": string }, "shared"?: bool }` | `SavedView`, at the end of its strip. `shared` is staff's (403). 422 lists every problem; 409 when the name is taken in its strip or the strip holds 40 |
| PATCH | `/orgs/{key}/views/{id}` | owner; staff for a shared one | `{ "name"?, "filter"?, "shared"?: bool, "position"?: int }` | `SavedView`. `shared: true` is staff's (403); `false` makes a shared view the caller's own. 404 for a view the caller may not change |
| DELETE | `/orgs/{key}/views/{id}` | owner; staff for a shared one | — | 204 |
| GET | `/orgs/{key}/projects` | member | — | `[Project]`, by name |
| POST | `/orgs/{key}/projects` | staff | `{ "slug", "name" }` | `Project`. The slug is lowercase kebab-case, at most 40 characters, unique in the org (409) |
| PATCH | `/orgs/{key}/projects/{slug}` | staff | `{ "name"?, "slug"?, "ship_on_verify"?, "auto_fix"?, "auto_fix_max_rounds"?, "approve_plans"?, "ready_after_build"?, "agent_resolves_conflicts"?, "merge_after_review"?, "doctor"?: { repository: DoctorSetting \| null } }` | `Project`. A new slug keeps the project's items and repositories; 409 when another project has it. `ship_on_verify`: a passing verification moves the project's items from Test to Ship; off unless set. `auto_fix`: a failing review sends the item back to Build by itself, at most `auto_fix_max_rounds` times (1 to 10, default 3; 422 outside) before staff take over ("The review's fix loop"); off unless set. `approve_plans`: staff approve each plan; `false`, a plan that passes with no open decision takes the item to Spec by itself and staff approve the spec only; on unless set. `ready_after_build`: the board marks the draft pull requests a passing build linked ready for review, and the item moves to Review; off unless set ("Staff approve specs only; ready after build"). `agent_resolves_conflicts`: the build's agent resolves a merge conflict that touches no contract file, else a person does; off unless set ("The build's merge conflicts"). `merge_after_review`: the board merges the pull requests whose check and review passed on their current head and that touch no contract file, else a person does; off unless set ("Merge after review"). `doctor`: per repository of the project, where its stage says what commit it runs; each named one is set, `null` removes it, the others stay; 422 for a name that is no repository of the project, an address that is not http(s), a value that is no JSON pointer, a label of more than 40 characters ("The doctor"). A body that names none of these is 422 |
| DELETE | `/orgs/{key}/projects/{slug}` | staff | — | 204. 409 while it holds items or repositories, or when it is the org's last project |
| GET, POST | `/orgs/{key}/projects/{slug}/repositories` | staff | `{ "name", "url", "github_full_name"? }` | `[Repository]` / `Repository`. A repository's name is unique in the org (409) |
| PATCH | `/orgs/{key}/repositories/{id}` | staff | `{ "project" }` (a slug) | `Repository`, moved to that project. 409 while an open item of its current project has a part that names it |
| GET, POST | `/orgs/{key}/members` | staff | `{ "email", "name"?, "password"?, "role", "space_id"? }` | `[Member]` / `Member`. A new email creates the user (`name` and a `password` the standard accepts required then). Making an existing person staff ends their sessions, and is 409 for someone with no password. Reporters and testers need a space; staff have none. `client_id`, the old name, is 422 |
| DELETE | `/orgs/{key}/members/{user_id}` | staff | — | 204: they leave the org, every session of theirs ends and any job they hold there is queued again; what they wrote stays. 409 for the org's last staff member |
| GET, POST | `/orgs/{key}/runners` | staff | `{ "name", "kind": "device" \| "github", "labels": [string] }` | `[Runner]` / `{ "runner": Runner, "token" }` — the token is shown once |
| PATCH | `/orgs/{key}/runners/{id}` | staff | `{ "paused"?: bool, "labels"?: [string] }` | `Runner`; `labels` replaces them (`push` lets it take the build) |
| POST | `/orgs/{key}/runners/{id}/token` | staff | — | `{ "runner": Runner, "token" }` — a new token, shown once; the old one stops working at once, jobs the runner holds may finish |
| DELETE | `/orgs/{key}/runners/{id}` | staff | — | 204. The runner's token stops working; every job it holds is a lost lease: queued again, or expired after its last attempt |
| GET | `/orgs/{key}/attention` | staff | — | `Attention`: what the board needs from staff that belongs to no item: the runners that reported they cannot work, each with what fixes it, and the queued jobs that no online, healthy, unpaused runner with their labels may take, oldest first (at most 50; a job waiting for its item's sort, or labelled `github`, is left out, and an org without a device runner, whose stations run in sessions, has none). Both apps show it above the board, `thrumctl board` first |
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
| PUT | `/orgs/{key}/dispatch` | staff | `{ "repo": "owner/name", "workflow": "thrum-station.yml", "ref": "main", "token_env": "THRUM_GITHUB_TOKEN" }` or `null` | the same, each field trimmed; 422 listing every problem at once: `repo` not `owner/name`, `workflow` not a `.yml` or `.yaml` file name, `ref` empty or with spaces, `token_env` not an upper-case variable name. `OrgDetail.dispatch` reads it back. queued jobs labelled `github` start that workflow with input `job_id`; the token is the org secret named `token_env`, else that variable on the board's host |
| GET | `/orgs/{key}/secrets` | staff | — | `[Secret]`, by name: never a value. 409 without `THRUM_SECRETS_KEY` on the board's host |
| PUT | `/orgs/{key}/secrets/{name}` | staff | query `project` (a slug: that project's secret, else the org's); `{ "value"?, "stations": [station kind], "sessions"?: bool, "connections"?: bool }` | `Secret`. With `value`: set it, or rotate it when it exists; without: change who receives it and keep the value (422 for a new one). `connections`: a connection may name it as `${NAME}`; left out, an existing secret keeps its mark and a new one has none. 422 lists every problem: the name (an environment variable, capitals, digits and `_`, at most 64; not `PATH`, `HOME`, `LD_*` …), neither stations nor `connections` for a station secret, stations, sessions or connections for a board's own one (`THRUM_…`), an empty value, one over 16 KiB or holding NUL. 409 without the key |
| DELETE | `/orgs/{key}/secrets/{name}` | staff | query `project` | 204; 404 when there is none. 409 without the key |
| POST | `/orgs/{key}/secrets/rekey` | staff | — | `{ "rekeyed": [name], "skipped": int, "unreadable": [name] }` (a name is `NAME` or `project/NAME`): every secret not under the board's current key sealed again under it, in one transaction, after the host got a new `THRUM_SECRETS_KEY` with the old one as `THRUM_SECRETS_KEY_PREVIOUS`; those already under it are skipped, those under a key the board does not have are named and left. 409 without the key |
| GET | `/orgs/{key}/events` | staff | query `kind`, `before` (an id) | `[OrgEvent]`, newest first, 100 at a time: `secret_set`, `secret_rotated`, `secret_scoped`, `secret_deleted`, `secrets_delivered`, `secrets_withheld`, `secrets_rekeyed`, `webhook_secret_revealed`, `webhook_secret_rotated`, `handoff_secret_revealed`, `handoff_secret_rotated`, `merge_unavailable` (`{ "repository", "reason" }`, once per repository: the board may not read or merge its pull requests), `sort_tuned` (`{ "outcome": "proposed" \| "no_better" \| "failed", "proposal_id", "base_version", "cost_usd_micros", "examples", "replayed", "cause"?, "problems"?, "scores"?, "regressions", "corrected_fixes", "confirmed_regressions" }`), `embeddings_failed` (`{ "cause" }`, when the org's embedding calls start failing), `embeddings_recovered` (`{}`, when one works again), `context_proposed` (`{ "outcome": "proposed" \| "failed", "proposal_id"?, "cost_usd_micros"?, "read"?, "cause"? }`), `related_tuned` (`{ "outcome": "proposed" \| "no_better" \| "failed", "tuning_id", "cost_usd_micros", "min_similarity"?, "identifiers_first"?, "f1"?, "cause"? }`), `routine_saved` (`{ "routine", "enabled", "connections" }`), `routine_deleted` (`{ "routine" }`), `connection_saved` (`{ "connection", "enabled", "secrets" }`), `connection_deleted` (`{ "connection" }`), `connections_delivered` (`{ "to": { "runner" }, "for": { "station" \| "chat" \| "routine" }, "connections", "secrets" }`), `runner_unhealthy` (`{ "runner", "runner_id", "cause", "detail" }`), `runner_recovered` (`{ "runner", "runner_id", "cause" }`, the cause it had), `ci_rerun_unavailable` (`{ "repository", "reason" }`, once: GitHub refused the board a rerun of failed CI jobs, 403 or 404, so it reruns nothing until staff grant Actions: Read and write). Names only, never a value |
| POST | `/orgs/{key}/webhook-secret/rotate` | staff | — | `{ "webhook_secret" }`, new and shown this once; GitHub's webhooks need it before they deliver again |
| POST | `/orgs/{key}/webhook-secret/reveal` | staff | — | `{ "webhook_secret" }`, once, for an org whose secret was never shown (one created by an earlier version); 409 once it was shown (at creation, here, or by a rotation): rotate it instead |
| POST | `/orgs/{key}/handoff-secret/rotate` | staff | — | `{ "handoff_secret" }`, new and shown this once; the product that signs its reports (`/handoff/{key}/reports`) needs it before they are accepted again |
| POST | `/orgs/{key}/handoff-secret/reveal` | staff | — | `{ "handoff_secret" }`, once, as the webhook secret's; 409 once it was shown |

```
Org       { "key", "name", "role": "reporter" | "tester" | "staff",
                "monthly_cap_usd_micros": int (0 = no cap),
                "spent_this_month_usd_micros": int | null (staff only),
                "closed_days": int (how many days a closed item stays on the board: the org's own, else the board's default) }
OrgDetail Org + { "workflow": workflow/v2,
                  "triage_idle_seconds": int | null (the org's own; null: the board's default),
                  "triage_idle_default_seconds": int (the board's default: THRUM_CHAT_IDLE_SECONDS),
                  "closed_days_own": int | null (the org's own window; null: the board's default),
                  "closed_days_default": int (the board's default: THRUM_BOARD_CLOSED_DAYS),
                  "dispatch": { "repo", "workflow", "ref", "token_env" } | null (staff only, null for others: where jobs labelled github start) }
Member        { "user": User, "role", "space": Space | null }
Project       { "slug", "name", "ship_on_verify": bool, "auto_fix": bool, "auto_fix_max_rounds": int,
                "approve_plans": bool, "ready_after_build": bool,
                "agent_resolves_conflicts": bool,
                "merge_after_review": bool,
                "doctor": { repository: DoctorSetting } ({} when none),
                "repositories": [Repository] }
DoctorSetting { "url": http(s) address that answers JSON, "pointer": JSON pointer to the commit
                it runs ("/git_sha"), "label"?: what it is called ("stage" when left out) }
Repository    { "id", "name", "url", "github_full_name": string | null, "project": slug }
BoardMerge    { "merges": bool,                       // the board merges it; false: staff do
                "because": string,                    // merges: what it merges it once ("GitHub says it can be
                                                      // merged"); else why staff do ("touches 2 contract files")
                "contract_files"?: int }              // the contract files its pull requests touch, when they are why
Runner        { "id", "name", "kind", "labels": [string], "paused": bool,
                "last_seen_at": time | null,
                "online": bool (seen in the last minute: its lease, its jobs' heartbeats, its health),
                "health": RunnerHealth | null (null: it can work, or never said) }
RunnerHealth  { "cause": "agent_sign_in" | "disk_full" | "repository_access" | "model_provider",
                "detail": string | null, "since": time | null,
                "checked_at": time | null (its last report), "next_check_at": time | null,
                "fix": string (what fixes it, for staff: "Sign Claude Code in again on runner ec2: …") }
Attention     { "runners": [Runner] (those with a health),
                "waiting": [{ "item": { "key", "title" }, "station", "queued_at", "labels": [string],
                              "why": "unhealthy" | "paused" | "offline" | "no_runner",
                              "runners": [string] (the runners with its labels, by name) }] }
Secret        { "name", "project": slug | null (every project), "stations": [station kind],
                "sessions": bool, "connections": bool (a connection may name it),
                "board_own": bool (a THRUM_… name, never delivered),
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
| GET | `/orgs/{key}/items` | member | query `state`, `space_id` (a space id, or `internal` for the items in no space; staff only), `project` (a slug), `epic`, `label`, `priority`, `kind`, `q`, `sort` (all optional) | `[ItemSummary]`, for staff most urgent first, then newest first; for reporters and testers newest first. `q`: words separated by spaces, each in the key, title or body (any case, `%` `_` `\` literal, at most 10). `label` (comma-separated) keeps the items carrying every one (any case), `priority` (comma-separated) those at any one, `kind` (comma-separated `bug`, `feature`, `task`, `epic`) those of any one. `sort`: `priority`, `newest`, `oldest`, `updated` or `key`. Every refused value is listed in one 422; `label`, `priority` and `sort=priority` are staff only (403). Items only, for staff too: a part is a row of its item (`parts`), never a card; `GET /items/AC-11.1` reads one. Staff's lists include epics, a reporter's or tester's their space's epics; a member is listed on its own too. `state` leaves epics out (they stand in no column). `epic` is staff only (403): `epic=AC-25` lists that epic's members (404 for no such item, 422 for an item that is not an epic); `epic=none` the items that are not epics and belong to no epic |
| GET | `/orgs/{key}/search` | member (a chat token too, as its owner) | query `q` (1–2,000 characters), `limit` (1–20, default 10) | `[{ "item": ItemSummary, "similarity": float \| null }]`, best first: the items the caller may see most like the text, ranked as a station's own search (`/runner/jobs/{id}/search`; "Related items by meaning"): those naming one of its identifiers (a key such as `AC-12`, a code such as `TI123456`, `api#351`) first, then by meaning (the text embedded by the board's model, at or above `THRUM_EMBEDDINGS_MIN_SIMILARITY`), else by its words when the board does not embed or the embedding call fails. `similarity` is `null` for an item found by an identifier or by words. Staff search every item of the org; a reporter or tester their own space's only, never an internal one, so a chat finds exactly what its owner may see. Items only, as in the list: no part (a row of its item), no epic, no item closed as a duplicate (its original stands for it). `item` is the list's `ItemSummary`, staff's fields empty for others. One embedding call per search, not counted in the org's spend (as a station's own search). Every refused value is listed in one 422 (`q` empty or longer than 2,000 characters, `limit` outside 1–20). By meaning at or above the question's floor and then by every word, as the org's chat file's `search` says (defaults when it has none, "Search by meaning") |
| POST | `/orgs/{key}/items` | anyone the workflow lets file | `{ "title", "body", "kind": "bug" \| "feature" \| "task" \| "epic", "project"?, "space_id"?, "context"?: {string: string}, "files"?: [FileRef], "priority"?: Priority, "labels"?: [string], "drive"?: bool }` | `Item`. `priority` and `labels` are staff only (403), recorded as their own timeline entries. `project` is a slug, required unless the org has exactly one project. A reporter or tester files for their own space; staff may name one, or none for an internal item. `client_id`, the old name, is 422, never read as none. `files` (uploaded first) open the conversation, before any station reads it. `kind: "epic"` is staff only (403) and takes `title`, `body` (the goal), `project` and optionally `space_id` (none: internal): `files` or `context` is 422, each listed, and a `space_id` that is no space of the org is 422. Filing an epic queues no station ("Epics") |
| GET | `/items/{item_key}` | who may see it | — | `Item` |
| POST | `/items/{item_key}/follow-ups` | who may see it, and whom the workflow lets file | `{ "title", "body"?, "context"?: {string: string}, "files"?: [FileRef] }` | `Item` (the follow-up). Reports a problem with an item in Ship or closed as done: a new `bug` that follows it up (`follows_up`), filed by the caller in the item's project and space, never a part or an epic. It joins the item's epic unless that is closed as won't do (a done epic reopens, `epic_added` and `epic_reopened` as for any member); `follow_up` goes on both timelines; the item's conversation gets `<follow-up key> reports a problem with this after release <tag>` (`since it shipped` before a release) and the follow-up's opens with `Follow-up of <key>: <title> (released in <tag>)`, with the `files`, both in the caller's name. Then intake runs as for any item. A hidden item is 404; every broken rule is a 422 listing them all ("Follow-ups") |
| PATCH | `/items/{item_key}` | staff | `{ "project" }` (a slug) | `Item`, moved with its parts to that project; the timeline says `project`. 422 for a part (it moves with its parent) or when a part's repository is not one of the project's; 409 while a station is queued or running on it or a part. A member of an epic leaves it (`epic_removed`, reason `moved to project <slug>`, on both timelines); an epic moves only while it has no members, else 409 |
| PUT | `/items/{item_key}/epic` | staff | `{ "epic": item key, "reason"? }` | `Item` (the member). Puts the item in that epic; in it already, nothing changes. Every broken membership rule is a 422 listing them all ("Epics"). An item in another epic moves only with a `reason`: `epic_removed` (with it) on the old epic and the item, then `epic_added`, in one transaction |
| PUT | `/items/{item_key}/duplicate-of` | staff | `{ "of": item key }` | `Item`. Rules the item a duplicate of `of`, as a triage's `fail` with `duplicate_of` does ("Duplicates"): an original that is itself a duplicate stands for its own original; open or closed as won't do, the item closes as won't do with the link; closed as done, the item follows it up as a possible regression and stays where it is. Every broken rule is a 422 listing them all: the item is an epic, a part, split into parts, or closed; it names itself; the original is an epic or a part. 422 when `of` is no item of the org. A reporter or tester who sees the item gets 403 |
| GET | `/items/{item_key}/related` | who may see it | — | `[Similar]`, best first, at most five: the items of its own space a station of this item gets ("Related items by meaning"), each with its similarity (`null` when found by words); staff also get their own `mark` of each pair. 404 for an item the caller cannot see |
| PUT | `/items/{item_key}/space` | staff | `{ "space_id": space id \| null, "reason"? }` | `Item`. Sets or clears the space of any item, an epic's included; `null` makes it internal. Its parts move with it. `space_id` is required (422 without it), and 422 when it is no space of the org; the same space again changes nothing. Every broken rule is a 422 listing them all ("Epics": a part follows its item; a member of an epic in a space moves only to that space or to internal; an epic moves only to a space all its members are in, or to internal). The timeline says `space`. A reporter or tester who sees the item gets 403 |
| PUT | `/items/{item_key}/priority` | staff | `{ "priority": Priority, "reason"? }` | `Item`. How soon it is worked on: the board lists it in that order and runners take its jobs in that order. The timeline says `priority` (`from`, `to`, `reason`); the same value changes nothing. 422 for a part (it runs at its parent's) or an unknown value |
| POST | `/items/{item_key}/labels` | staff | `{ "add"?: [string], "remove"?: [string] }` | `Item`. Adds and removes labels in one change: trimmed, lowercased, letters, digits, `-`, `_`, `:` and `.`, at most 40 characters and 20 per item; every refused label is listed in the 422. The timeline says `labels` (`added`, `removed`); no change records nothing |
| DELETE | `/items/{item_key}/epic` | staff | `{ "reason" }` | `Item` (the member), out of its epic. 422 without a reason, or when it belongs to no epic |
| POST | `/items/{item_key}/moves` | per workflow | `{ "to": State, "reason"? }` | `Item`. An epic takes `{ "to": "close", "reason" }` (won't do, by hand) or `{ "to": "open", "reason"? }` (reopen one closed as won't do), staff only; any other `to` is 422, and so is a column name that is not one. The move commits at once and the first station of the column entered starts. A move with `reason` in its `MoveView` needs one from a person (closing as won't do, failing a test, going back a column, shipping work done elsewhere): 422 without it, and it becomes the feedback of that first station. A person's move into Ship links, as `pull_request` links, the pull requests its reason names: a link, `owner/name#12`, or `repo#12` for a repository of the item's project by its name or the name in its `owner/name`; from Plan, Spec, Build or Review (staff only, "shipped elsewhere") a reason that names none is 422. A pull request the board knows is released closes the item as done at once, as entering Ship does. A staff move from Plan or Spec into Review ("built elsewhere") names its pull requests the same way: 422 when it names none, or when one is in none of the project's repositories, merged (ship it instead) or closed, or when several in one repository cannot be read on GitHub (their branches say how they stack), each listed in `details`. The board reads them on GitHub before the move's transaction; one is linked and becomes the item's branch, and the item stands in Review; several split the item into one part per pull request, each filed in Review on its pull request's branch and stacked by base branch in one repository, and the item stands in Build following them. A draft holds its check until GitHub says it is ready for review (`moved`/`filed` `drafts`); in a project with `ready_after_build` the board marks it ready after the move commits, as for a build. Staff give such an item a Verification with `thrumctl edit KEY --verification-file F`; without one the verify says so A move whose `requires` are not met (approving a plan or a spec that has not passed) is 409, and so is approving a plan or a spec while a decision it asked is open: "answer the open decisions first" |
| POST | `/items/{item_key}/skip` | staff | `{ "station": StationKind, "reason" }` | `Item`. Skips a station that holds the item (its last run did not pass, or expired): the column's next station starts. 409 when it holds nothing |
| GET | `/items/{item_key}/messages` | who may see it | query `after` (a message id, default 0), `wait` (seconds, at most 30) | `{ "messages": [Message], "assistant": Assistant, "changed": bool, "updated_at" }`. With `wait`, the answer waits until something about the item changes (a message, an event, a job); `changed` then says the item should be read again |
| POST | `/items/{item_key}/messages` | who may see it | `{ "body"?, "files"?: [FileRef] }`: text (at most 8 000 characters), files (at most 10, each uploaded by the caller to the org), or both | `Message`. A reporter or tester writing while the chat waits for them (`waiting.kind` `reporter`) starts it again, and so does staff on an item they filed (they are its reporter); other staff leave a note. A part's conversation is its parent's |
| GET | `/items/{item_key}/messages/{id}/files/{n}` | who may see it | — | the `n`th file of message `id`: pictures inline, the rest as a download; always `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox` |
| POST | `/items/{item_key}/claim` | staff | `{ "station": StationKind, "flows"?: bool, "features"?: bool, "connections"?: bool }` | `{ "job": job/v3, "job_token", "lease_seconds": 14400, "env": { NAME: value }, "connections": Connections, "connections_withheld": [string] }`: the station's job taken into the caller's own session, the one that waits or a new one where staff may run it; answered with the runner endpoints and the job token. `flows`: the session reads the feature map's screens inside screens, their actions and its flows; without it the job's map is flat. `features`: the session reads the job's features and reports what verify proved of them; without it the job carries none. `connections`: the connections granted to the station come too, for a run in a fresh session, except one that needs a secret not marked for sessions, which `connections_withheld` names; without it none. 409 while a runner works on it |
| POST | `/items/{item_key}/drive` | staff | — | `Item`, driven from the caller's own session ("Driven from a session"): no runner takes its jobs, nor its parts', while the drive holds; driving it again renews it. 422 for an epic, a part or a closed item; 409 while another person drives it |
| DELETE | `/items/{item_key}/drive` | staff | — | `Item`, handed back to the runners (timeline `drive_released`, with `given_back`: the stations whose jobs the driver's session held, now queued again, each with its own `job_requeued`). 422 when nobody drives it |
| POST | `/items/{item_key}/rerun` | staff | `{ "station": StationKind, "feedback"? }` | `Item`. *Send back*: runs a station of the item's column again, with `feedback` in its job. An open run of it is cancelled first, and so are the open runs of the column's stations before it (running the plan by hand makes the chat moot). 422 when the station does not run in the item's column |
| POST | `/items/{item_key}/sort` | staff | `{}` | `{ "artifact": artifact/v3 \| null }`. Sorts the item now ("Sort"): the run's artifact, `null` when nothing was left to ask (every mark the file covers set by a person). 409 when the org has no sort file; 422 for an epic or a part |
| POST | `/items/{item_key}/decisions/{id}/answer` | staff | `{ "choice"?: int, "other"?: string, "note"?: string, "lesson"?: bool }` | `Item`. Answers decision `id` of this item: exactly one of `choice` (an option's index, from 0) and `other` (a non-empty answer of one's own, only when the decision's `other` is true), else 422. 409 when the decision is not open; 404 when the item has no such decision. Answering the last open blocking decision of an artifact runs its station again at once, as a send back whose feedback lists that artifact's answers. `lesson: true` proposes a lesson for that station ("Decisions") |
| PUT | `/items/{item_key}/contract` | staff | `{ "directive", "context", "verification" }` | `Item` |
| PUT | `/items/{item_key}/thinking` | staff | `{ "station": StationKind, "model"?: string \| null, "effort"?: Effort \| null }` | `Item`. Staff choose what a station runs with on this item, not capped by its step. An absent field stays as it is, `null` clears it; a half staff did not set is the step's own. With both cleared, what an artifact asked applies again. The timeline says `thinking`. 422 when the station is not in the workflow or does not run on this item (build, check and review run on parts; the others on the item) |
| POST | `/items/{item_key}/parts` | staff | `{ "parts": [{ "title", "repository", "tasks", "after"?: [int \| { "part", "wait": "stack" \| "merged" }], "pull_request"?: url }] }` | `Item` (the parent). Splits an item by hand, or adds parts to one already split. The parts are keyed `AC-11.1`, `AC-11.2` on. A bare number in `after` waits for that part to be merged. At least two parts for a first split. A part naming a pull request the item links takes it over; its build does not run again. 422 for an item that is a part, that is not in Build, or a part that stacks on two parts of its repository |
| POST | `/items/{item_key}/blockers` | staff | `{ "blocker": item key, "until": "stack" \| "merged" \| "verified" \| "released" }` | `Item`. The item's build waits until the blocker gets there, or for `stack` until the blocker's build passed; a link already there takes the new kind, and is then staff's. A link on a split item holds its parts' builds too. A queued build no one took (the item's, or a part's) is cancelled while the link holds it, and the build is queued once it no longer does. A passing plan or spec may declare a link itself (`waits_for`, "Waits a station declares"). Two parts of one item stack or wait for `merged` only; a stack is between parts of one item, on at most one part of its repository. 422 for a cycle, an item and its own part, or another org |
| POST | `/items/{item_key}/unblock` | staff | `{ "blocker": item key, "reason" }` | `Item`. Drops the link, staff's or a station's, with the reason kept on the timeline; the build is queued when nothing else holds it, and so are the builds of the item's parts |
| GET | `/artifacts/{id}` | who may see its item | — | the `artifact/v2` or `artifact/v3` document, as the run wrote it; a reporter or tester gets it without its `decisions` |
| GET | `/artifacts/{id}/files/{name}` | who may see its item | — | the file's bytes, with its media type |

```
State       "plan" | "spec" | "build" | "review" | "test" | "ship" | "close"   // the columns, in order
ItemSummary { "key": "AC-12", "title", "kind": "bug" | "feature" | "task" | "epic",
              "state": State | EpicState,               // an epic's own state, never a column
              "outcome": "done" | "wont_do" | null,     // how a closed item ended; null for an epic
              "waiting": Waiting | null,                // null while a station works on it
              "needs_you": bool,                        // it, or an open part of it (staff), waits for the caller and nothing
                                                        // works on it or its parts; or a part waits for the
                                                        // caller's merge, whatever its siblings do; false for an epic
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
              "blocked_by": [{ "key", "title", "state", "until": Until, "reached": bool,
                               // staff only: who made the link, and a station's reason
                               "set_by"?: { "kind": "staff" | "agent", "name"?, "station"?: "plan" | "spec" },
                               "reason"?: string,
                               "via"?: item key   // on a part: the item whose link it is; dropped there
                             }],
              "blocked": bool,          // some link still holds its build; a part's item's links count
              "branch": string,         // its build's branch: "thrum/ac-12", "thrum/ac-12.1"
              "decisions_open": int,    // its decisions waiting for staff: open, but for the sort's
                                        // the board settles; 0 for reporters and testers
              "epic": { "key", "title" } | null,   // the epic it belongs to; null for a reporter or tester who cannot see it
              "progress": Progress | null,         // an epic's, derived from the members the caller sees; null for other items
              "in_columns": bool | null,           // an epic's: the caller's choice, its members in the board's columns (true until they choose); null for other items
              "priority": Priority | null,          // staff only; a part shows its parent's; null for reporters and testers
              "labels": [string],                  // staff only, sorted; empty for reporters and testers
              "created_at", "updated_at",
              "closed_at": time | null }           // when it reached Close; null while open, and for an epic
Priority    "urgent" | "high" | "normal" | "low"
EpicState   "open" | "done" | "wont_do"
Progress    { "total", "closed_done", "closed_wont_do",
              "by_state": { "plan", "spec", "build", "review", "test", "ship" },  // open members per column
              "held",                   // open members a station holds (needs_human, fail or error), or one of their parts
              "working",                // open members with a queued or leased job, on them or a part
              "needs_you" }             // open members whose Member.needs_you is true for the caller
PartRow     { "key": "AC-12.1", "title", "number", "repository", "state", "outcome",
              "after": [item key],      // the siblings it waits for: the graph
              "waits": [{ "key", "until": "stack" | "merged", "reached": bool }],   // the same edges, how
              "blocked": bool, "working": bool,
              "jobs": [{ "station", "status", "created_at", "by", "claimed" }],    // what runs on it
              "waiting": Waiting | null,   // as the part's own ItemSummary says: merge once its check and review passed
              "needs_you": bool,           // it waits for the caller and nothing works on it
              "stack": StackPlace | null,  // its place in its repository's stack: [api 1/2]
              "branch": string, "base": string | null, "behind": bool,
              "pull_request": { "kind", "url", "title" } | null }
StackPlace  { "index": int, "size": int }  // from 1, among the parent's parts in that repository
Until       "stack" | "merged" | "verified" | "released"
Waiting     ( { "kind": "reporter" }                     // the chat asked; the reporter's answer runs it again
            | { "kind": "held", "station", "verdict" }   // run it again, send it back, or skip it
            | { "kind": "blocked" }                      // a link holds its build
            | { "kind": "approval", "station" }          // the plan or spec passed: staff approve
            | { "kind": "tester" }                       // in Test: a tester passes or fails it
            | { "kind": "merge",                         // in Review, its check and review passed: staff merge
                "ci_failed"?: [string],                  // staff only: CI jobs that failed again on its head after
                                                         // the board reran them once
                "board"?: BoardMerge } )                 // staff only, with merge_after_review: the board's merge
            + { "on": "reporter" | "staff" | "tester" | null }   // who must act: reporter,
                                                       // staff (held, approval, merge), tester; null for blocked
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
              "needs_you": bool,                        // it, or an open part of it, waits for the caller and nothing works on it;
                                                        // or a part waits for the caller's merge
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
                                 "by": { "name": string | null }, "at": time,
                                 "settled": bool },   // the board took the likeliest option; by.name null
              "asked_at": time,
              "settles_at": time | null }   // an open sort decision the board settles then unless staff answer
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
              "waiting": { "reporter", "approval", "held", "blocked", "tester", "merge" }, "working",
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
                           "repositories": [{ "repository", "count" }] },
              "reviews": Reviews }
              // pull requests and commits are repository-wide
Reviews     { "runs",                                  // non-error review runs in the window
              "first_round": { "items", "passed" },    // items and parts whose first non-error review ran in
                                                       // the window, and those whose first review passed
              "by_severity": [{ "severity", "findings", "per_review": number | null,  // blocking, major, minor, nit
                                "fixed", "ignored", "wrong", "dropped", "open", "unknown" }],
              "outcomes": { "fixed", "ignored", "wrong", "dropped", "open", "unknown" },
              "wrong_rate": number | null,             // wrong ÷ (fixed + ignored + wrong + dropped)
              "fixed_share": number | null }           // fixed ÷ (fixed + ignored); null: nothing to divide
              // findings of reviews in the window, by effective outcome; open and
              // unknown are in no rate
Spread      { "count", "median": number | null, "p90": number | null }
```

Timeline kinds and their `data`:

| `kind` | `data` |
|---|---|
| `filed` | `{ "state", "part_of"?, "number"?, "pull_request"?: url, "drafts"?: [url] }`; an epic's `state` is `"open"`; a part filed with its pull request built elsewhere is in Review and says which, and `drafts` when that draft holds its check |
| `moved` | `{ "from", "to", "reason"?, "pull_requests"?: [url], "drafts"?: [url], "outcome"?, "approved"?: { StationKind: artifact id }, "follows"?: item key, "ship_on_verify"?: true, "auto_fix"?: object, "duplicate_of"?: item key, "plan"?: artifact id, "approve_plans"?: false }`: `plan` and `approve_plans` when a passing plan took the item to Spec in a project where staff approve specs only (actor `system`); `pull_requests` when a person's move into Ship linked the pull requests its reason names, or a move of work built elsewhere named them (linked on the item, or on its parts when it split, the move then `to: "build"`); `drafts` when a draft among them holds the check until it is ready; `duplicate_of` when the board closed it as a duplicate (actor `system` for a triage's ruling, the person for staff's); `follows` when the board moved it after its parts or its parent (actor `system`); `auto_fix` when the review's fix loop moved it (actor `system`): `{ "round", "max_rounds", "artifact_id", "findings": int }` back to Build, `{ "round" }` back to Review. History written by an earlier version names the old states |
| `auto_fix_exhausted` | `{ "station": "review", "artifact_id", "rounds", "max_rounds", "findings": [Finding] }` — the review still found blocking or major problems after the project's last fix round (`findings`: those that count, confirmed or unverified, each with its `locations`); the item is held in Review for staff (actor `system`) |
| `split` | `{ "parts": [{ "key", "number", "title", "repository", "after": [item key], "waits": [{ "key", "until" }] }] }` |
| `blocked` | `{ "by", "until", "station"?, "artifact_id"?, "reason"? }` — staff made the link, or (actor `agent`, with the station, its artifact and its reason) a passing plan or spec declared it; a station's entry is staff only |
| `unblocked` | `{ "by", "reason", "station"?, "artifact_id"? }` — staff dropped the link, or (actor `agent`, staff only) a later run of the station that declared it no longer names it |
| `wait_refused` | `{ "by", "until", "station", "artifact_id", "reason", "why" }` — a wait a plan or spec declared that the board could not apply; the artifact stands (staff only) |
| `skipped` | `{ "station", "reason" }` — staff skipped a station that held the item |
| `lesson_proposed` | `{ "lesson_id", "station", "text" }` — a run that carried feedback proposed a lesson |
| `job_queued` | `{ "job_id", "station" }` |
| `job_requeued`, `job_expired` | `{ "job_id", "station" }` |
| `cap_reached` | `{ "station", "spent_usd_micros", "cap_usd_micros" }` |
| `requeued` | `{ "station", "cause", "job_id", "artifact_id", "attempt", "of": 3 }` — its run ended for its runner's trouble (`artifact_id`, an error with an infrastructure `cause`), and the board queued the station again at once (actor `system`); staff only ("Failed runs heal themselves") |
| `requeue_stopped` | `{ "station", "cause", "artifact_id", "times" }` — the station already ran again three times for its runner's trouble since the item entered the column or a person ran it; the item is held for staff (actor `system`); staff only |
| `ci_rerun` | `{ "url", "workflow", "run_url", "head_sha" }` — a GitHub Actions workflow failed on the head of its pull request `url` and the board reran its failed jobs, once for that head (actor `system`); staff only ("CI failures get one rerun") |
| `ci_rerun_failed` | `{ "url", "workflow", "run_url", "error" }` — GitHub refused that rerun for a reason other than a missing permission; staff only |
| `ci_failed` | `{ "url", "workflow", "jobs": [string], "head_sha", "run_url", "attempt" }` — the workflow failed again on that head after the rerun: the jobs that failed (actor `system`); while the item waits for the merge its `waiting.ci_failed` names them; staff only |
| `budget_raised` | `{ "station", "cause": "time_budget" \| "dollar_budget", "from", "to", "artifact_id", "job_id", "by": "board" \| "staff" }` — the run `artifact_id` stopped at its budget and the station runs again with `to` (seconds, or micro-dollars), continuing it: the board's first raise (actor `system`) or staff's answer to its decision (the person); staff only |
| `artifact` | `{ "artifact_id", "station", "verdict", "summary", "cost_usd_micros", "flags": [string] }`; a sort's (`station: "sort"`) has actor `system` and is staff only |
| `sent_back` | `{ "station", "feedback": string \| null }` |
| `contract` | `{}` — staff edited the contract |
| `forge` | `{ "event", "url", "ignored": string \| null, "via"?: "sync" \| "board" }`: `via` when the history sync saw the change (`sync`, the webhook's event name, `pull_request.merged` for a merge) or the board made it itself (`board`: it marked the pull request ready); those record only what moved something |
| `thinking` | `{ "station", "model", "effort", "by": "artifact" \| "staff", "artifact_id"?, "from"?: StationKind }`: an artifact asked the next station for a model and effort (actor `agent`, on the part or item where that station runs), or staff set or cleared theirs (the override as it now is) The sort's: `{ "station", "model", "effort", "by": "sort", "complexity", "confidence" }`, actor `system`, staff only |
| `behind` | `{ "by": part key, "url": string \| null }`: the part it stacks on got new commits (actor `system`) |
| `decisions_dropped` | `{ "reason", "decisions": [{ "key", "station", "question" }] }`: open decisions became `dropped`: a new run of their station, the item leaving their column, or the item closing (actor `system`); staff only |
| `merged_by_board` | `{ "url", "head_sha", "merge_sha", "check", "review", "why" }`: the board merged the pull request itself, with a merge commit at the head its check and review passed on (actor `system`); the forge's move to Test follows (`forge`, `via: board`). For a pull request in a GitHub stack, GitHub's stack merge did it: recorded when GitHub says it landed, `why` ending "GitHub merged it with its stack merge", before the `closed` webhook's own move to Test |
| `merge_refused` | `{ "url", "head_sha", "reason" }`: the board could not merge it at this head (closed, a draft, not targeting the default branch, a conflict, behind its base, GitHub refused, or no permission); recorded once per head, and the item waits for staff (actor `system`); staff only |
| `review_rerun` | `{ "stations": [StationKind], "heads": [{ "url", "head_sha" }], "job_id", "why" }`: its passing check or review did not record the pull requests it read (written before the board recorded them), so the board ran `stations` again on these heads, once per station (actor `system`); staff only |
| `check_rerun` | `{ "heads": [{ "url", "head_sha" }], "job_id", "check", "why" }`: its check (`check`, an artifact id) handed over or broke while CI was still running on these heads, and every check run there has finished since, so the board ran it again, once (actor `system`); staff only |
| `restarted` | `{ "column": "review", "because": "new_commits" \| "new_base", "cancelled": [StationKind] }`: new commits reached its pull request while it stood in Review; the column's open runs (`cancelled`) were cancelled and its stations start again from the first (actor `forge`). It ends what held it or let it wait for the merge |
| `caught_up` | `{}`: its build passed after it was behind |
| `retargeted` | `{ "url", "by": part key, "from": branch, "to": branch }`: the part it stacked on was merged, and the board pointed its pull request at the default branch |
| `retarget_skipped`, `retarget_failed` | `{ "url", "by", "reason" }` or `{ "url", "by", "error" }`: the board could not retarget it (no GitHub token, or GitHub refused); retarget it by hand |
| `marked_ready` | `{ "url" }`: the board marked the draft pull request a passing build linked ready for review (actor `system`) |
| `mark_ready_skipped`, `mark_ready_failed` | `{ "url", "reason" }` or `{ "url", "error" }`: the board could not mark it ready (no GitHub token, not a pull request on GitHub, or GitHub refused); the item stays in Build: mark it ready by hand |
| `already_ready` | `{ "urls": [string] }`: a build passed and every open pull request of the item (the build's links and the item's) was ready for review already, so GitHub sends no `ready_for_review`; the board moved the item to Review itself, the forge's move, its check queued (actor `system`) |
| `project` | `{ "from", "to" }` — staff moved the item (and its parts) to another project; slugs |
| `space` | `{ "from", "to", "reason"? }` — staff moved the item (and its parts) to another space; the spaces' names, `null` for internal; staff only |
| `priority` | `{ "from", "to", "reason"? }` — staff set the priority; staff only. The sort's: `{ "from", "to", "by": "sort", "confidence" }`, actor `system` |
| `labels` | `{ "added": [string], "removed": [string] }` — staff changed the labels; staff only. The sort's add `"by": "sort", "group", "confidence"`, actor `system`; staff answering a sort's decision add `"group"`; the board settling one adds `"by": "settled", "group"`, actor `system` |
| `decision_asked` | `{ "key", "question", "blocking": bool, "station": StationKind }` — a run asked staff a decision (actor `agent`; `system` for a sort's); staff only |
| `decision_answered` | `{ "key", "question", "answer", "by": { "name": string \| null }, "settled"?: true }` — staff answered it; `answer` is the option's label or their own text; staff only. `settled`: the board answered a sort's decision nobody answered, with its likeliest option (actor `system`) |
| `epic_added` | `{ "epic", "member" }` — on both the epic's and the member's timeline; a reporter or tester sees it only when they see both the epic and the member |
| `epic_removed` | `{ "epic", "member", "reason" }` — on both timelines, seen as `epic_added`. Moving the member to another project says `moved to project <slug>` |
| `follow_up` | `{ "origin", "follow_up", "released_version": string \| null, "possible_regression"?: true }` — a follow-up was filed, on both the origin's and the follow-up's timeline, actor the person who filed it; a reporter or tester sees it only when they see both. `possible_regression` when a triage (actor `agent`) or staff named an item closed as done as what it duplicates: it is linked as a follow-up instead |
| `duplicate` | `{ "item", "original", "by": "triage" \| "staff" }` — the item was closed as a duplicate of the original, on both timelines, actor `system` for a triage's ruling and the person for staff's; a reporter or tester sees it only when they see both |
| `duplicate_suspected` | `{ "item", "original" }` — a triage held the item for staff, naming what it may duplicate; staff only |
| `epic_closed` | `{ "reason" }` — staff closed the epic as won't do |
| `epic_reopened` | `{ "reason"? }` when staff reopened it, `{ "because": "member_reopened" \| "member_added" }` when a done epic reopened by itself (actor `system`); the second is staff only |

## MCP

Outside `/api/v1`, for MCP clients: the board as a remote MCP server over streamable HTTP, and
where to sign in for it.

| Method | Path | Returns |
|---|---|---|
| GET | `/.well-known/oauth-protected-resource`, also `…/mcp` | `{ "resource": "<board>/mcp", "authorization_servers": ["<board>"], "bearer_methods_supported": ["header"], "resource_name": "thrum" }` (RFC 9728) |
| GET | `/.well-known/oauth-authorization-server` | `{ "issuer": "<board>", "authorization_endpoint", "token_endpoint", "registration_endpoint", "response_types_supported": ["code"], "grant_types_supported": ["authorization_code"], "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none"], "scopes_supported": [] }` (RFC 8414) |
| POST | `/mcp` | JSON-RPC 2.0: a message or an array of them, answered as JSON (never a stream); 202 with no body when none needs an answer. 401 with `WWW-Authenticate: Bearer resource_metadata="<board>/.well-known/oauth-protected-resource"` without an MCP session (a person's own session is not one); 403 for an `Origin` that is not the board's |
| GET | `/mcp` | 405: the board sends no messages of its own |

`<board>` is `THRUM_PUBLIC_URL`, else the request's host (`http` only for `localhost`, `127.0.0.1`
and `[::1]`). The methods are `initialize` (protocol `2025-06-18`, `2025-03-26` or `2024-11-05`,
the newest when another is asked), `ping`, `tools/list` and `tools/call`; any other is error
`-32601`. The board keeps no MCP session. Each tool is one or two calls of this API made with the
client's session, so it sees and is refused exactly as its person; a refusal is the tool's result
with `isError` and the text `the board answered <status>: <message>`, then each detail on its own
line. `org` is optional when the person belongs to one org.

| Tool | Arguments | Calls |
|---|---|---|
| `list_orgs` | — | `GET /orgs`, each with `projects: [{ "slug", "name" }]` from `GET /orgs/{key}/projects` and, for staff, `spaces: [name]` from `GET /orgs/{key}/spaces` |
| `search_items` | `query`, `org`?, `limit`? | `GET /orgs/{key}/search` |
| `list_items` | `org`?, `waiting_for_me`?, `state`?, `project`?, `epic`?, `kind`?, `label`?, `priority`?, `q`?, `sort`? | `GET /orgs/{key}/items`; `waiting_for_me` keeps those whose `needs_you` is true |
| `read_item` | `key` | `GET /items/{key}`, with `conversation`: the `messages` of `GET /items/{key}/messages` |
| `read_artifact` | `id` | `GET /artifacts/{id}` |
| `read_file` | `key`, `message`, `n`, or `artifact`, `name` | `GET /items/{key}/messages/{message}/files/{n}` or `GET /artifacts/{artifact}/files/{name}`, as an `image` content block for a picture, `text` for text, else an embedded `resource` |
| `related_items` | `key` | `GET /items/{key}/related` |
| `list_decisions` | `org`?, `status`? | `GET /orgs/{key}/decisions` |
| `create_item` | `kind`, `title`, `body`, `org`?, `project`?, `space`? (a name, or `internal`), `priority`?, `labels`?, `context`?, `files`? | `POST /orgs/{key}/files` for each file, then `POST /orgs/{key}/items` |
| `comment` | `key`, `body`?, `files`? (one at least) | `POST /orgs/{key}/files` for each file, then `POST /items/{key}/messages` |
| `file_follow_up` | `key`, `title`, `body`?, `context`?, `files`? | `POST /orgs/{key}/files` for each file, then `POST /items/{key}/follow-ups` |
| `approve` | `key` | `GET /items/{key}`, then `POST /items/{key}/moves` to the move whose `requires` are not empty; without one, or while it is not `ready`, the tool refuses before calling |
| `move_item` | `key`, `to`, `reason`? | `POST /items/{key}/moves` |
| `send_back` | `key`, `station`, `feedback` | `POST /items/{key}/rerun` |
| `run_station` | `key`, `station` | `POST /items/{key}/rerun` without feedback |
| `skip_station` | `key`, `station`, `reason` | `POST /items/{key}/skip` |
| `answer_decision` | `key`, `decision` (its key or the start of its id), `choice`? (from 1) or `other`?, `note`?, `lesson`? | `GET /items/{key}`, then `POST /items/{key}/decisions/{id}/answer` with `choice` from 0 |
| `set_priority` | `key`, `priority`, `reason`? | `PUT /items/{key}/priority` |
| `change_labels` | `key`, `add`?, `remove`? | `POST /items/{key}/labels` |
| `set_space` | `key`, `space` (a name, or `internal`), `reason`? | `GET /orgs/{key}/spaces`, then `PUT /items/{key}/space` |
| `set_project` | `key`, `project` | `PATCH /items/{key}` |
| `mark_duplicate` | `key`, `of` | `PUT /items/{key}/duplicate-of` |
| `edit_contract` | `key`, `directive`?, `context`?, `verification`? | `GET /items/{key}`, then `PUT /items/{key}/contract` with each field not given as it was; an item without a contract needs all three |
| `set_epic` | `key`, `epic`, `reason`? | `PUT /items/{key}/epic` |
| `remove_from_epic` | `key`, `reason` | `DELETE /items/{key}/epic` |
| `block` | `key`, `blocker`, `until` | `POST /items/{key}/blockers` |
| `unblock` | `key`, `blocker`, `reason` | `POST /items/{key}/unblock` |
| `split_item` | `key`, `parts` | `POST /items/{key}/parts` |
| `set_thinking` | `key`, `station`, `model`?, `effort`? (`null` clears one) | `PUT /items/{key}/thinking` |
| `sort_item` | `key` | `POST /items/{key}/sort` |

A file travels as `{ "name", "data": base64, "media_type"? }` (the type by the name's extension
when left out), at most 10 in a call, inside the 8 MB a `POST /mcp` may carry; every file that
cannot go is named at once and nothing is sent. Each tool carries `annotations.readOnlyHint`.
The tools from `approve` on are staff's acts, as the app and `thrumctl` make them: refused to
others as the endpoint refuses them, and recorded on the timeline as the person's (actor
`staff`). Their descriptions and the `initialize` instructions tell the client to make one only
when its person asks for it. Not served over MCP: claiming and answering a station's job (its
job token and its `env` of org secrets would enter the agent's context; `thrumctl claim` writes
them to files), the org's settings, the board chat and the account.

To connect Claude Code to a board for everyone working in a repository, commit a `.mcp.json`:

```json
{ "mcpServers": { "thrum": { "type": "http", "url": "https://board.example.com/mcp" } } }
```

Each person approves the server once, signs in through the browser when Claude Code asks, and
approves the client on the board.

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
`docs/examples/chat-example.json` is AC's; the default is `claude-sonnet-5-5` at `medium`.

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
| POST | `/runner/lease` | runner | `{ "job_id"?, "wait"?, "chat"?: bool, "tasks"?: bool, "routines"?: bool, "surveys"?: bool, "upkeeps"?: bool, "mcp_commands"?: bool, "flows"?: bool, "features"?: bool }` | `{ "job": job/v3, "job_token", "lease_seconds", "env": { NAME: value }, "github_tokens"?: { "owner/name": token }, "connections"?: Connections }`, or 204 when nothing matches the runner's labels. With `wait` (seconds, at most 30) it answers as soon as a job is queued; jobs queued together go out by their item's priority (a part's parent's), then in the order they were queued. `env` holds the org secrets this run receives as environment variables ("Secrets"); the runner passes them to the agent's process only and takes their values out of what it reports. `github_tokens`, for a review job and a check job only, are installation tokens of the org's GitHub App for the job's repositories whose owner it is installed on, minted for this lease and stored nowhere. A review's may write pull requests and nothing else: the runner posts the review with them, so it appears as the app. A check's may read GitHub Actions and nothing else: the runner reads what CI said on the pull request's head with them, the failed jobs' logs included. Absent when the app is not installed there or GitHub refuses the permission, and the runner then uses its own credentials. Every job carries the item's `conversation` as it stands at the lease, files included; triage talks in it, the other stations read it. `station.model` and `station.effort` are staff's choice, else what an earlier artifact asked under the step's ceiling, else the step's; `station.chosen_by` says which. A job queued in earlier versions is still `job/v2` |
| PUT | `/runner/health` | runner | `{ "cause": "agent_sign_in" \| "disk_full" \| "repository_access" \| "model_provider" \| null, "detail"?: string, "since"?: time, "next_check_at"?: time }` | `Runner`. The runner says it cannot work, and why, or (`cause: null`) that it can again ("Failed runs heal themselves"). While its cause is set the board leases it nothing (a lease names no job, 204), except a job it asks for by id (a GitHub Actions run). `detail` is kept to 500 characters; a change of cause records `runner_unhealthy` or `runner_recovered` in the org's events and refreshes its boards. A budget is no cause a runner reports (422). Counts as the runner being seen |
| POST | `/runner/jobs/{id}/heartbeat` | job | — | `{ "lease_seconds" }`; counts as its runner being seen |
| GET | `/runner/jobs/{id}/search` | job, `read_item`; triage, plan, spec or review | query `q` (at most 2,000 characters) | `[{ "item": RelatedItem, "similarity": float \| null }]`, at most five: the items of the job's scope like the text: naming one of its identifiers first, then by meaning (the text embedded), else by words. 403 for another station, 422 for an empty `q` |
| GET | `/runner/jobs/{id}/items/{key}` | job, `read_item`; triage, plan, spec or review | — | `{ "key", "title", "body", "state", "outcome", "stations": [{ "station", "summary", "body" }] }`: an item the job may read (its own, its parent, one of its scope), with its latest passing triage, plan, spec and close (bodies up to 6,000 characters). 404 for any other |
| GET | `/runner/jobs/{id}/decisions` | job, `read_item`; triage, plan, spec or review | query `q` (optional) | `[{ "item", "question", "answer", "answered_at" }]`: decisions staff answered on the job's item and its space's items, newest first, at most 30 |
| GET | `/runner/jobs/{id}/artifacts/{artifact_id}` | job | — | an artifact (`v2` or `v3`) the job may read |
| POST | `/runner/jobs/{id}/files?name=…&media_type=…` | job | the raw bytes (≤ 20 MB) | `{ "name", "media_type", "sha256", "bytes" }`. Any media type; the runner names it by the file's extension (`image/png`, `image/gif`, `video/webm` for a browser's recording, …) and leaves a file over 20 MB out, naming it at the end of the artifact's body |
| GET | `/runner/jobs/{id}/messages` | job, `read_messages` | query `after`, `wait` | `{ "messages": [Message] }` after `after`, waiting up to `wait` seconds for one |
| POST | `/runner/jobs/{id}/messages` | job, `write_message` | `{ "body" }` | `Message`: the agent writes in the item's conversation |
| GET | `/runner/jobs/{id}/messages/{message_id}/files/{n}` | job, `read_messages` | — | a file of the item's conversation, for the agent to look at |
| POST | `/runner/jobs/{id}/artifact` | job | an `artifact/v2` or `artifact/v3` (a part's key needs `v3`) | `{ "accepted": true, "flags": [string] }`, and the job token dies; 422 lists every problem and leaves the job leased, so a corrected artifact can follow |

## Forge and products

| Method | Path | Auth | Body |
|---|---|---|---|
| POST | `/forge/github/{org_key}` | `X-Hub-Signature-256: sha256=<hmac of the body with the webhook secret>` | a GitHub webhook (`push`, `pull_request`, `release`, `workflow_run`, `check_run`, `check_suite`, `ping`); `pull_request`, a completed `workflow_run`, `check_run` or `check_suite` also has the board look at its merge of the items that link the pull request; a `push` to a repository's default branch reads its features again ("Features") |
| POST | `/forge/github-app` | `X-Hub-Signature-256` with the GitHub App's webhook secret (`THRUM_GITHUB_APP_WEBHOOK_SECRET`) | the app's webhook, for every installation: routed to the org that connected the event's `installation.id` and handled as that org's own webhook; `installation` (`deleted`, `suspend`, `unsuspend`) and `installation_repositories` (`added`, `removed`) keep the board's record of the installation. An installation no org connected answers 200 with `ignored`. Orgs without the app keep their own webhook |
| POST | `/handoff/{org_key}/reports` | `X-Thrum-Signature: sha256=<hmac of the body with the handoff secret>` | see below |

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

and gets `{ "key": "AC-12", "login_code": "…" | null, "url": "…" }` — `url` opens the item in the app, when the board knows its public address (`THRUM_PUBLIC_URL`). `login_code` is null, and `url` a plain link to the item, for anyone who can sign in another way (staff, an admin, or an account with a password or a second factor) and for anyone who also belongs to another org. A product vouches for its own reporters, never for the board's staff or another org's people. `issued_at` must be within five minutes;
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
  or every commit of the tag for a first release, with `THRUM_GITHUB_TOKEN`.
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

### Staff approve specs only; ready after build

Two project settings, each changed with `PATCH /orgs/{key}/projects/{slug}` or `thrumctl
project set`:

- **`approve_plans`** (on by default). Off, a plan that passes with no open decision takes the
  item from Plan to Spec once nothing else runs in Plan and the workflow has that move: the
  board's move (actor `system`, `moved` with `plan` and `approve_plans: false`), and the spec
  starts. It approves nothing: `approved` keeps no plan, and the spec reads the latest passing
  one. A plan that passes with open decisions waits as before: staff answer them and approve
  it. An item with parts, or a plan that fails, waits for staff too. Sending the item back from
  Spec to Plan runs the triage and the plan again, and the plan's next pass takes it forward
  again.
- **`ready_after_build`** (off by default). On, once a build passes and its item (a part: its
  own) still stands in Build with nothing else running there, the board marks each pull
  request the build linked that is still an open draft ready for review on GitHub (GraphQL
  `markPullRequestReadyForReview`; GitHub's REST API cannot), with the token that retargets a
  stack (the org's GitHub App installation, else `THRUM_GITHUB_WRITE_TOKEN`, else the read
  token). It does so after the artifact is accepted, outside its transaction, and does not hold
  the runner's answer. Each one marked is on the item's timeline (`marked_ready`) and is applied
  as GitHub's `ready_for_review` would be (`forge` with `via: board`): the item moves to Review
  at once and the check starts; the webhook's event, when it comes, finds it there. One it
  cannot mark says why (`mark_ready_skipped`, `mark_ready_failed`) and the item stays in Build.
  A pull request already ready or closed is left alone. When none was left to mark because
  every open pull request of the item (those the build linked and those the item links) is
  ready already, as after staff send an item back from Review, no `ready_for_review` will come:
  the board moves the item to Review itself, as that event would (`already_ready`, then the
  forge's move, the check first). A draft it could not mark, or a pull request it could not
  read, keeps the item in Build. A build of the review's fix loop is not
  marked: the loop has already taken the item back to Review. Staff moving work built elsewhere
  into Review has the board mark its named drafts the same way, the move being the
  sign-off; there the `ready_for_review` starts the Review column the draft held.

### The build's merge conflicts

A build's runner merges the branch's target into an existing branch that is behind it, and, when
a push is refused because the branch moved on the remote, the branch's own head; never a rebase.
When such a merge conflicts, **`agent_resolves_conflicts`** (off by default, `PATCH
/orgs/{key}/projects/{slug}` or `thrumctl project set`) decides who resolves it. On, and when no
conflicting file is a contract file (`.thrum/contract-paths` of the default branch and the
target), the build's agent resolves it with a merge commit, and the runner checks the merge
before it pushes; a merge it cannot confirm answers `needs_human` with the files. Off, or when a
contract file conflicts, the build answers `needs_human` with a handover, as before, and the
agent does not run. The board sends the setting on each build job (`job/v3`
`agent_resolves_conflicts`).

### Merge after review

**`merge_after_review`** (off by default, `PATCH /orgs/{key}/projects/{slug}`). On, the board
merges an item's (or a part's) pull requests itself when every one of these holds: it waits in
Review for its merge; no blocking decision is open and no "blocked by" link is unmet; its latest
check and review in the column are passing artifacts (not skips) whose `pull_requests` read each
of its open pull requests at the same head and base; the review found each touches no contract
file (`contract_files` `touched` with no file: a repository without `.thrum/contract-paths`, an
unknown list, or no record keep it for staff); CI did not fail again on its head; the
board knows of no newer head; a stacked part's part below is merged and its check and review ran
again since its pull request targets the default branch; and GitHub, read just before, has it
open, not a draft, at the approved head, on the default branch and `mergeable_state` `clean` (or
`has_hooks`). It merges all of an item's pull requests in the order its review read them, or
none, with `PUT /repos/{o}/{r}/pulls/{n}/merge` `{ "merge_method": "merge", "sha": head }`, the
org's GitHub App installation token, else `THRUM_GITHUB_WRITE_TOKEN`, else the read token; each
merge is `merged_by_board` and is applied as GitHub's merge would be (`forge` `via: board`: the
item moves to Test, the part above is retargeted to the default branch and, in such a project,
its Review column starts again, `restarted` with `because: new_base`).

What GitHub does not allow yet (`unknown`, `blocked`, `unstable`, a new head or base) is looked
at again and said on the wait; a refusal (closed, a draft, another base, `dirty`, `behind`, a
405/409/422 from the merge) is `merge_refused`, once per head, and the item waits for staff
with the reason; a 401/403/404 or no credential is that and `merge_unavailable` in the org's
events, once per repository. The board looks in its background tick (every 60 seconds at most
for a pull request it found waiting), after a passing check or review is accepted, and on the
`pull_request`, `check_run`, `check_suite` and `workflow_run` webhooks; `board_merges` makes each
look idempotent. For staff, the merge wait carries `board` (`BoardMerge`): "The board merges
this when …", or why staff merge it ("touches 2 contract files"), and a merge the board makes
has `needs_you` false. Contract files and production (the release) stay a person's.

A pull request in a GitHub stack (GitHub's stacked pull requests: a `stack` on the pull request,
or the plain merge answering 403 "Merging stacked PRs via this endpoint is not supported") is
merged through GitHub's asynchronous merge instead: `PUT
/repos/{o}/{r}/pulls/{n}/merge-async` `{ "merge_method": "merge", "merge_action": "direct_merge",
"sha": head }`. GitHub merges it in the background: the board keeps the request
(`board_merges.github_request`), the wait says "The board merges this when GitHub finishes
merging it with its stack merge", and it finishes when GitHub's `closed` webhook says it merged
or when the board's look at `GET …/merge-async/{uuid}` (on an event, else a minute after the
last) does: `merged_by_board`, then the move to Test. A `failed` result is `merge_refused`, once
per head. Only the lowest unmerged pull request of a stack targets the default branch, so the
board merges a stack one part at a time, bottom up, as before.

A passing check or review that does not record the head it read of an open pull request (a
older runner) runs again: the check, and the review after it, when the
check is the one, else the review; once per item, set of heads and station (`review_rerun`), when
the item waits for its merge, no decision is open, nothing blocks it, CI did not fail again and
the board knows each open pull request's head (and, when only the review is old, the check
passed on it). A check held `needs_human` or `error` runs again once GitHub's check runs on each
head (`GET /repos/{o}/{r}/commits/{sha}/check-runs`) have all completed and one completed after
the check started: CI was still running when it read it (`check_rerun`, once per heads). The
looks after an accepted artifact and on the webhooks queue them at once; a sweep every 15
minutes finds the rest, keeping at most 10 of an org's re-runs queued or running and asking
GitHub about at most 20 held checks. Until it runs, the wait's `board` says "its review re-run
and pass: the review was written before the board recorded pull requests" (`merges: true`); a
second run on the same heads that records nothing again leaves it to staff, with why. A person's
session answer is not run again.

### CI failures get one rerun

The board handles GitHub's `workflow_run` webhook (`completed`), from the org's webhook and the
GitHub App's. A workflow that ended `failure` or `timed_out` on the head commit of a pull
request an open item or part links (the run names it; a fork's, by the board's record of open
pull requests at that head) has its failed jobs rerun once for that head and workflow
(`POST /repos/{owner}/{repo}/actions/runs/{run_id}/rerun-failed-jobs`, with the org's app
installation token, else `THRUM_GITHUB_TOKEN`; `ci_rerun`). A webhook delivered twice is one
failure. A second failure of that workflow on that head is `ci_failed` on the timeline, with the
jobs that failed (`GET …/runs/{run_id}/jobs`), and the item's `waiting` for a merge carries them
(`ci_failed`, staff only) until a run of it passes on that head. New commits are a new head.
GitHub refusing the rerun with 403 or 404 is said once in the org's events
(`ci_rerun_unavailable`) and nothing else happens; another refusal is `ci_rerun_failed`. The app
needs Actions: Read and write and the Workflow runs event (deploy/compose/README.md).

### Failed runs heal themselves

- **A cause.** A runner names why an `error` run ended when it can tell: `artifact/v3` `cause`.
  Claude Code's own reason is kept in the error, also when it exits non-zero.
- **The runner's trouble** (`agent_sign_in`, `disk_full`, `repository_access`,
  `model_provider`): the runner stops leasing and reports itself (`PUT /runner/health`) before the
  artifact; the board queues the station again at once, in the same column and place, with the
  same feedback, budget and `continues` (`requeued`), for a healthy runner. At most three times
  since the item entered its column, the column started again or a person ran the station; the
  fourth such error holds the item (`requeue_stopped`). The runner checks itself again, by the
  cause, after 1, 2, 4, 8, 16 and then every 30 minutes, and reports `cause: null` once it
  works (docs/runner.md). Staff see it in `GET /orgs/{key}/attention`.
- **A budget stop** (`time_budget`, `dollar_budget`): the first one of a run that continues no
  other runs the station again with half as much again of the budget that stopped it, at most
  twice the step's own (`budget_raised`, by `board`), and `job/v3` `continues` naming the stopped
  artifact; the runner tells the new run what the stopped one had done (its `## Progress`) and,
  for a build, restores its work (docs/runner.md). A stop of a run that continued one, or of one
  already at twice the step's budget, holds the item with a board decision on its artifact (key
  `raise-budget`, not blocking): option 0, "Raise to <half as much again> and run again", queues
  the station with that budget, continuing the run (`budget_raised`, by `staff`); option 1,
  "Leave it", changes nothing. It proposes no lesson (422 with `lesson`).

### The doctor

- **Before verify's agent runs**, a verify job of an item whose project names a `doctor` for a
  repository with a merged pull request of the item (or of its parts) whose merge commit the
  board knows carries `job/v3` `doctor`: `{ checks: [{ repository, url, pointer, label, merges:
  [{ pull, name: "api#12", sha }] }] }`. The runner reads each `url` (10 seconds), takes the
  commit at `pointer`, and asks its checkout whether each merge commit is in it (`git
  merge-base --is-ancestor`, fetching what the shallow clone lacks); it attaches what it read as
  `doctor.json` (`doctor/v1`, `schemas/doctor.v1.json`).
- **Not deployed yet**: no agent runs and nothing is spent. The artifact is `error` with cause
  `not_deployed` and says what waits (`## Error`: "Waiting for deploy of api#12 (stage runs
  372c9eb)…"). The board queues verify again in the same column and place with a not-before:
  5 minutes, then 10, 20 and every 30 (`deploy_waiting` on the timeline, staff only: `{ station,
  job_id, artifact_id, waiting, since, next_at, attempt }`); a queued job is leased no sooner. It
  is not the runner's trouble (the runner keeps leasing; it does not count against the three
  requeues) and not a fail. After 6 hours of waiting since the column started (or a
  person ran verify) it is not queued again: the item is held by that artifact for staff
  (`deploy_wait_stopped`, staff only). Staff run verify again as for any held station.
- **What the doctor cannot read** (no answer, an answer that is not JSON, no commit at the
  pointer, a commit the clone cannot find): verify runs anyway, and its artifact says "doctor
  could not read …" under `## Doctor`.
- What an item's verify waits for is `GET /items/{key}/features` `deploy` (staff only):
  `DeployWait { "state": "waiting" | "held", "text": "waiting for deploy of api#12 (stage runs
  372c9eb)", "waiting": [string], "since", "next_at": time | null, "attempts": int }`.

`GET /healthz` returns `ok`. A path under `/api/v1` that matches no route answers 404 `not_found`.

## What a station's artifact does

A column's stations run in order: entering the column queues the first, and each
pass queues the next. A station that does not pass holds the item there (`waiting.kind`
`held`) until it runs again, is sent back or is skipped.

**Who it waits for**. `waiting.on` says who must act: `reporter` for `reporter`,
`staff` for `held`, `approval` and `merge`, `tester` for `tester`, `null` for `blocked`. `needs_you` is
decided per request from the caller's access, on the items they can see: staff for `staff`, and
for `reporter` on an item they filed; a reporter for `reporter`; a tester for `tester`, and for
`reporter` on an item they filed. Lists, item reads, an epic's members and its
`progress.needs_you` all say it the same way, so the apps and `thrumctl` agree. A parent with
parts follows them, on its card and as an epic's member row alike (staff only, as
parts are theirs): it needs the caller when one of its open parts waits for them and nothing
works on it or its parts; or when a part waits for their merge, whatever its siblings do, as a
merge is never held up by a sibling's work. Each `PartRow` says what that part waits for.

**Waiting for the merge**. An item or part in Review waits for staff to merge its pull
request (`waiting.kind` `merge`) once every station of the column that runs on it passed since it
entered the column (or since new commits started the column again), or staff skipped it, and
nothing runs there: in the standard workflow its check and its review. A send back or a move out
and back ends the wait until they pass again, and so do **new commits**: when GitHub's
`synchronize` (or the history sync reading a new head) reaches the pull request of an item or
part in Review, the column's open runs are cancelled and its stations start again from the first
(the check), as a move into Review would; the timeline says `restarted`. So the wait always
describes the pull request's current head. In Build nothing restarts: the build's own commits
come back to Review with it. The merge itself moves it to Test (the forge's `pull_request`
`closed` with `merged`), as before. The review's artifact lists, under
`## Read before merging`, the files of the repository's `.thrum/contract-paths` the pull request
touches: those are what staff read, with the evidence, before merging (docs/runner.md).

| Station, verdict | Effect on the item |
|---|---|
| any, pass, with `next` (v3) | kept for the next station of the chain that the workflow runs, and its next run gets it under its step's ceiling ("Thinking") |
| triage, pass | the contract is written from Directive, Context and Verification; the plan starts |
| triage, needs_human with Questions | the chat waits for the reporter (`waiting.kind` `reporter`) |
| triage, fail, with `duplicate_of` (v3) | by the original's standing ("Duplicates"): open or closed as won't do, the item closes as won't do with the link, the original gets its evidence, and its reporter gets the original's updates; closed as done, it follows the original up as a possible regression and stays held |
| triage, needs_human, with `duplicate_of` (v3) | `duplicate_suspected` for staff, or a possible regression as above |
| triage, any but error | the board asks staff open decisions about items like it outside its space ("Duplicates") |
| plan, pass, with no open decision | in a project where staff approve specs only (`approve_plans` false), the item moves to Spec once nothing else runs in Plan ("Staff approve specs only; ready after build"); otherwise it waits for staff to approve the plan |
| build, pass | its pull request links are kept; the item stays in Build until the pull request is ready, unless the review's fix loop brought it there: then it returns to Review at once ("The review's fix loop"). In a project with `ready_after_build`, the board marks its draft pull requests ready itself. A part is no longer behind, and the parts stacked on it in its repository start |
| review, any | the GitHub reviews it links (`…/pull/<n>#pullrequestreview-<id>`, kind `other`) are kept on the item or part |
| review, fail | in a project with `auto_fix`, while rounds are left, the item moves back to Build with the blocking and major findings that count (confirmed or unverified) as the build's feedback; after the last round, or without the option, it is held in Review ("The review's fix loop") |
| review, pass, with only minor, nit, plausible or rejected `findings` | nothing moves: the item waits in Review for staff to merge (`waiting.kind` `merge`), the findings are advice on GitHub |
| verify, pass | in a project with `ship_on_verify`, the item moves to Ship once nothing else runs in Test ("Ship on verify"); otherwise it waits for a tester |
| any, needs_human, with `decisions` (v3) | the decisions are kept as *blocking*: the item is held until staff answer them, and answering the last one runs the station again with the answers ("Decisions") |
| plan or spec, pass, with `decisions` (v3) | the decisions are kept as *open*: approving that plan or spec is 409 until each is answered |
| plan or spec, pass (v3) | its `waits_for` become links the agent set, and the waits its earlier runs declared and it no longer names are dropped ("Waits a station declares"); one the board cannot apply is said as `wait_refused` |
| spec, pass, with `parts` | approving it files the parts (`AC-11.1` on, each in Build) and queues the builds of those that wait for nothing, their item's links included; the parent builds nothing. Each part's build gets its `parts[].thinking`, else the spec's `next` |

A move out of a column cancels that column's open runs. Close runs the close station only for
an item that will not be done.

### The review's fix loop

- **The review reviews the pull request.** The runner checks out the head of each pull request
  the item (a part: its own) links on GitHub, and the branch it targets; the review reads the
  diff with read-only git, following the repository's CLAUDE.md and its
  `.claude/skills/review/SKILL.md` when it has one. The check runs on the same head.
- **Contract files**. Before a review, the runner reads the globs of
  `.thrum/contract-paths` from the branch each pull request targets (never from its head) and
  tells the review which changed files they match; the review's artifact carries
  `## Read before merging` with them, appended by the runner when the review left it out.
  Board-side nothing changes: the section is one more in the body.
- **Findings.** A review lists what it found in `artifact/v3` `findings` (`Finding`, below) as
  well as in its `## Findings` section. A blocking or major finding fails it; with only minor and
  nit ones (or none) it passes; a pass with a blocking or major finding, or a fail whose findings
  are all minor or nit, is refused (422).
- **Verified findings**. After a runner's review, an independent verifier that sees
  only the code and that one finding checks its first 10 blocking or major findings and sets
  each one's `verification`: `confirmed`, `plausible` or `rejected`, with a reason (a verifier
  that could not answer gives `plausible`, `Not verified: …`). A finding **counts** when it is
  blocking or major and its verification is absent or `confirmed`; only counting findings decide
  the verdict (the 422s above), feed the build and `auto_fix_exhausted`. A pass may therefore
  list plausible or rejected blocking or major findings. The artifact keeps every finding with
  its own severity; the body's `## Verification` says what each verifier found. A review from a
  person's session is not verified: an artifact carrying a `verification` is refused (422) when
  its runner is a `session` or the job is claimed by a session, unless the runner's code ran it in
  a fresh session (`runner: { "kind": "session", "fresh": true }`). A finding no verifier was
  started for (past the cap, or with too little time or dollars left) stays unverified and
  counts.
- **On GitHub.** The runner posts each run's findings on each pull request as one review, event
  `COMMENT` (never `APPROVE` or `REQUEST_CHANGES`), with an inline comment for each finding on a
  line (a rejected one is left out, a plausible one is posted as minor, "not confirmed"), using its own GitHub token; the review's URL is a link of the artifact and then of the
  item. A rerun posts a new review; none is edited or deleted. A finding with `locations`
  gets an inline comment at each place whose line is inside a right-side hunk of the
  pull request's diff, an extra place's saying it is the same problem as the first; its other
  places are listed in the review's body, and GitHub's 422 still puts every comment there.
- **Back to Build.** In a project with `auto_fix`, a failing review moves the item (or part)
  Review → Build (`moved` with `auto_fix`), and the build runs with its blocking and major
  findings that count as `feedback`, one line each: `- [major] src/a.rs:12: what is wrong Fix:
  the change`, ending ` Also at: src/b.rs:4, src/c.rs.` when the finding has `locations`.
  The build commits the fixes on the same branch and pushes; when it passes, the item moves back
  to Review by itself, because its pull request is already ready for review. The check runs
  first, then the review.
- **The rounds.** A review job carries `auto_fix: { rounds, max_rounds }`: the rounds made since a
  person or the forge last moved the item, or staff last sent one of its stations back. Once
  `rounds` is `max_rounds`, a review that still fails answers `needs_human` (the runner's
  Handover lists the open findings), the item is held in Review, and the timeline says
  `auto_fix_exhausted` with those findings. Staff send the build or the review back (the count
  starts again), skip the review, or move the item.
- **Scoped fix rounds**. A review job with `rounds` of 1 or more carries
  `last_review` (`LastReview`, below), filled from the review artifact the latest auto-fix
  `moved` event names since the count's reset: its findings in order, every severity, without
  those its verifier rejected, and the head it read of each pull request (its `pull_requests`).
  None on round 1, after a send-back or a person's move, without `auto_fix`, or when that review
  has neither findings nor heads (a review a session wrote itself records no heads). The review then:
  - gives each previous finding a status in `artifact/v3` `previous_findings` and a
    `## Previous findings` section, listing a not-fixed blocking or major one again in
    `findings`. On `pass`, `fail` and `needs_human` the board refuses (422) a missing section,
    a number with no status, one outside the list, one given twice, and statuses on a job
    without `last_review`; an `error` needs none;
  - judges new findings only in the diff since that head (`git diff <sha>..HEAD`, limited to the
    pull request's own files), or in the whole pull request, saying so, when the head is unknown,
    cannot be fetched or is no longer an ancestor (a force-push);
  - in every review, round 1 included, searches the codebase for each new blocking or major
    finding's pattern and lists every other hit as its `locations`.
- **Work built elsewhere** has no approved spec, and its fix is a build all the same
 . A build job is queued with **`fix_without_spec: true`** when its item (a part: the
  approval it took from its item) has no approved spec, links a pull request, and the job carries
  feedback: the fix loop's findings, or the reason a person gave for the move to Build. Its
  runner writes no spec file and builds from the feedback on the item's branch, the pull
  request's. A build job without an approved spec and without the field is refused by its
  runner (`error`: "the build has no approved spec"): a first build, or one nobody said what to
  fix in.
- **Off** (the default), a failing review holds the item in Review, and Build → Review waits for
  the pull request's `ready_for_review` or staff, as before. On for org AC's acme project
  (migration 0019).

```
Finding     { "severity": "blocking" | "major" | "minor" | "nit",
              "repository"?: string,                  // the repository's name; when the item has PRs in several
              "file", "line"?: int,                   // from 1, in the PR's version; absent for a whole file
              "locations"?: [Location],               // the problem's other places, same repository, at most 30
              "problem", "fix",
              "verification"?: Verification }         // the runner's verifier only; blocking or major only
Location    { "file", "line"?: int }                  // no place twice, the first (file, line) included
Verification { "result": "confirmed" | "plausible" | "rejected",
              "reason" }                              // 1–1000 characters; `Not verified: …` when the verifier could not answer
LastReview  { "artifact_id",                          // the review that sent the item back to Build
              "findings"?: [Finding],                 // its findings without rejected ones; numbered from 1
              "heads"?: [ReviewedHead] }              // at least one of the two; at most 20 heads
ReviewedHead { "url", "repository", "head_sha" }      // the commit it read of that pull request; one per url
PreviousFinding { "finding": int,                     // its number in last_review.findings, from 1
              "status": "fixed" | "not_fixed" | "not_applicable",
              "reason"? }                             // required unless fixed (blank counts as none there); at most 1000 characters
```

### Review finding outcomes

The board records each finding of a review (`artifact/v3`, not `error`) when it accepts the
artifact, one row per finding, and decides what became of it once its pull request ends. Staff
only: a reporter or tester gets 403 for the findings of an item they see, 404 for one they do
not see, and 404 for a finding.

| Method | Path | Token | Body | Returns |
|---|---|---|---|---|
| GET | `/items/{item_key}/review-findings` | staff | — | `[ReviewFinding]` of the item and its parts, newest review first, in the review's order inside one |
| POST | `/review-findings/{id}/wrong` | staff | `{ "reason"?: string }` (at most 1 000 characters; blank is none) or none | `ReviewFinding`, `outcome: "wrong"`, with who marked it and when. Allowed at any time, before or after its pull request ended; the computed outcome stays in `computed`. 409 when it is wrong already, 422 for a longer reason or an unknown field |
| POST | `/review-findings/{id}/restore` | staff | `{}` or none | `ReviewFinding` with the mark cleared: its computed outcome again, or `open`. 409 when it is not wrong |

```
ReviewFinding { "id", "item": item key (a part's own key when the review ran on a part),
              "artifact_id", "round": int,           // its review's place among the item's non-error reviews, from 1
              "ordinal": int,                        // its place in the review's findings, from 1
              "reviewed_at": time,                   // when the review was accepted
              "severity": "blocking" | "major" | "minor" | "nit",
              "repository": string | null, "file", "line": int | null,
              "problem", "fix",
              "verification": string | null,         // the finding's `verification.result`, when it has one
              "pull_url": url | null,                // the pull request it is about; null: none found
              "pull_end": "merged" | "closed" | null,
              "outcome": "open" | "fixed" | "ignored" | "dropped" | "unknown" | "wrong",
              "computed": "fixed" | "ignored" | "dropped" | "unknown" | null,  // the board's, under a wrong mark too
              "basis": "window_changed" | "window_kept" | "file_changed" | "file_kept" | "file_gone"
                     | "unreadable" | "no_pull_request" | null,
              "wrong_by": name | null, "wrong_at": time | null, "wrong_reason": string | null }
```

- **Which pull request.** The artifact's `pull_requests` entry of the finding's repository, else
  its only entry, and that entry's `head_sha` is the reviewed head. Without one (a person's
  session, an older runner): the item's `pull_request` link in the finding's repository, else its
  only link, and the reviewed head is found when it is judged (the last commit of the pull
  request committed at or before `reviewed_at`). None at all: `unknown`, `no_pull_request`.
- **The end.** A merge or a close, from the webhook, the history sync or the board's own merge,
  ends the open findings of that pull request; a reopen clears what it decided (never a wrong
  mark), and it is decided again at the next end.
- **The rule.** Within about a minute of the end, the board reads the file at the reviewed head
  and at the pull request's final head:
  - a finding on line `L`: the lines `L-2..=L+2` of the reviewed file (clipped to it, trailing
    whitespace trimmed) still found as consecutive lines anywhere in the final file is
    `window_kept`, else `window_changed`;
  - a finding without a line: the file's blob changed is `file_changed`, else `file_kept`;
  - the file gone at the final head is `file_gone` (`fixed`);
  - the file or the line missing at the reviewed head, a binary file or one over 1 MB, or five
    failed reads of GitHub: `unknown`, `unreadable`.
  Changed is `fixed`. Kept is `ignored` for a merged pull request and `dropped` for one closed
  without merging. It judges the lines around the finding, not whether the change addressed it:
  `wrong` is staff's override.
- **The effective outcome** is `wrong` when staff marked it, else the computed one, else `open`.
- **Past reviews** are recorded by the same pass, at most 50 artifacts a minute, oldest first,
  their ends taken from the pull requests the history sync read.
- No timeline event and no field of `Item` carries an outcome.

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
  says `"routines": true` ("Routines"), a `feature_survey` only with `"surveys": true`
  ("Feature map"), a task that starts a connection's command only with
  `"mcp_commands": true`; a routine's run, a survey and a check carry `connections`,
  a survey also `env` (the secrets granted to verify, for the agent's environment).
  `BoardTask`: `id`, `kind` (`related_judge`, `routine`, `connection_check`, `feature_survey`), `org`, `model`,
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
| PUT | `/orgs/{key}/connections/{name}` | staff | `ConnectionBody` | `Connection`, created or replaced; a changed server forgets its check. 422 lists every problem: the name (`[a-z0-9][a-z0-9-]{0,31}`, not `thrum`), the title, the url (http or https) or command, header and variable names, a credential-looking header or variable (`authorization`, `token`, `secret`, `password`, `api-key`, `cookie`) whose value names no `${NAME}`, a `${` left open, a name that is not a secret's or is the board's own (`${THRUM_OUT_DIR}` excepted in a command), a station granted twice, a tool name (the server's, never Claude Code's `mcp__<name>__<tool>`), a chat grant with no role, then each named secret not marked for connections, then each granted tool that is none of the catalog's (only while the server is unchanged since its check) |
| DELETE | `/orgs/{key}/connections/{name}` | staff | — | 204; 409 while a routine names it |
| POST | `/orgs/{key}/connections/{name}/check` | staff | `{}` | `Connection`: an HTTP server asked for its tools at once (`health` `ok` or `failed`); a command's check queued for a runner with `--mcp-commands` (`checking`) |

```
ConnectionBody { "title", "description"?: string (the agents read it), "template"?: string,
              "enabled"?: bool (true),
              "server": { "type": "http", "url", "headers"?: { name: string } }
                      | { "type": "stdio", "command", "args"?: [string], "env"?: { NAME: string } },
              "grants"?: { "stations"?: [{ "station": station kind, "tools"?: [tool] }],
                           "chat"?: { "roles": [role], "tools"?: [tool] } } }
              Any string of `server` may name an org secret as ${NAME}. A command's may also name
              ${THRUM_OUT_DIR}, no secret: the runner fills it with the run's directory, whose
              files a job attaches to its answer; it is not in `secrets`. `tools` empty: every tool;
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

### Feature map

What the board knows of a project's app: its screens (some inside others: a tab, a dialog, a
form, one record of a list), with how to reach each (a path from the app's base address that
the project's context names, a menu path, or a step from the screen it lives in), what it shows,
the actions that lead from it to the next screen, and flows, named paths through those actions.
Kept current by the verify station and by surveys, and edited by staff. Every project of every
org has one, empty until something fills it. Staff only (403 for anyone else; 404 for another
org's survey); it is never part of what reporters and testers read.

| Method | Path | Token | Body | Returns |
|---|---|---|---|---|
| GET | `/orgs/{key}/projects/{slug}/feature-map` | staff | — | `FeatureMap` |
| PUT | `/orgs/{key}/projects/{slug}/feature-map/entries/{entry}` | staff | `EntryEdit` | `MapEntry`, created (it needs a `title`) or changed. Each field whose value changes becomes staff's (`staff_fields`) and drops its proposal; a value sent unchanged changes nothing. 422 lists every problem: the slug (`[a-z0-9][a-z0-9-]{0,63}`), then each field's as in a report's screen, then what only the map knows: a `parent` that is not an entry, lives in this entry or is 8 screens deep, an action that leads to no entry. An unknown field is 422 |
| DELETE | `/orgs/{key}/projects/{slug}/feature-map/entries/{entry}` | staff | — | 204; its last content stays in its `deleted` change. The entries that lived in it stand on their own (`parent` and `step` cleared, each an `updated` change), and an action that led to it leads nowhere. A run that reaches it again adds it anew |
| POST | `/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/mark` | staff | `{ "status": "seen" \| "stale", "reason"? }` | `MapEntry`; `reason` only with `stale` (≤ 1,000 characters). A later run's observation may change it again |
| POST | `/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/proposals/{field}/accept` | staff | — | `MapEntry`: the run's value replaces staff's, and the field is the runs' to keep current again. 404 for no proposal of that field; 409 when a proposed `parent` no longer fits the map |
| POST | `/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/proposals/{field}/dismiss` | staff | — | `MapEntry`: staff's value stays, still theirs |
| GET | `/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/screenshot` | staff | — | the entry's picture, with its media type; 404 when it has none |
| PUT | `/orgs/{key}/projects/{slug}/feature-map/flows/{flow}` | staff | `FlowEdit` | `MapFlow`, created (it needs a `title` and `steps`) or changed, its changed fields staff's as an entry's are. 422 lists every problem: the slug, the title, the summary (≤ 1,000 characters), each step (an `entry` that is a slug, an `action` or a `note`), 1 to 40 steps, then each step whose `entry` is not in the map. A step's `action` may be one the map does not have yet: the step then reads as stale |
| DELETE | `/orgs/{key}/projects/{slug}/feature-map/flows/{flow}` | staff | — | 204; its last content stays in its `deleted` change |
| POST | `/orgs/{key}/projects/{slug}/feature-map/flows/{flow}/proposals/{field}/accept` | staff | — | `MapFlow`: what the run walked replaces staff's `title`, `summary` or `steps`, and the field is the runs' again. 404 for no proposal of that field |
| POST | `/orgs/{key}/projects/{slug}/feature-map/flows/{flow}/proposals/{field}/dismiss` | staff | — | `MapFlow`: staff's value stays, still theirs |
| GET | `/orgs/{key}/projects/{slug}/feature-map/changes` | staff | query `entry` or `flow` (a slug; neither: everything) | `[MapChange]`, newest first, at most 100 |
| PUT | `/orgs/{key}/projects/{slug}/feature-map/survey` | staff | `SurveySettings` | `Survey`. 422 lists every problem: the time zone, the schedule (five cron fields, two runs at least a day apart over the next 20), the model, a `max_usd_micros` above 0, `max_turns` 1–400, `timeout_seconds` 300–7 200, `queue_seconds` 60–86 400, the runner labels |
| POST | `/orgs/{key}/projects/{slug}/feature-map/surveys` | staff | `{}` | 202 `SurveyRun`, queued. 409 while the project's last survey is queued or running, or the org's monthly cap is reached; 422 when no connection is granted to verify (the survey's browser) |
| GET | `/orgs/{key}/projects/{slug}/feature-map/surveys` | staff | — | `[SurveyRun]` without `report`, newest first, at most 30 |
| GET | `/feature-surveys/{id}` | staff | — | `SurveyRun` with its `report` |

```
FeatureMap  { "project": slug, "project_name", "version": int (0 before the first change; each
              change adds one), "entries": [MapEntry] (by area, then title, then slug; an
              entry's `parent` makes the tree), "flows": [MapFlow] (by title),
              "backlog": [BacklogItem] (what the last survey that reported saw a way to and did
              not open), "backlog_at": time | null,
              "counts": { "seen": int, "stale": int, "proposals": int (entries' and flows'),
                          "flows": int, "stale_flows": int, "backlog": int },
              "survey": Survey }
MapEntry    { "slug", "title", "kind": "page" | "record" | "tab" | "dialog" | "form",
              "area": string | null, "parent": slug | null (the entry it lives in),
              "step": string | null (how it is reached from its parent: "click the \"Ticket\"
              tile"; only with a parent), "url": string | null (a path from the app's base
              address: "/accounting/invoices", "/accounting/invoices/{id}" for a record),
              "menu": [label] (clicked in order), "summary": string | null (what it shows),
              "notes": string | null, "fields": [label], "actions": [MapAction],
              "shortcuts": [{ "keys", "does" }],
              "api": [{ "method": "GET" | "POST" | "PUT" | "PATCH" | "DELETE", "path" }],
              "status": "seen" | "stale", "status_reason": string | null (why it is stale),
              "screenshot": { "name", "media_type", "bytes" } | null (…/screenshot serves it),
              "seen": { "at", "item": key | null (its verify's item), "survey": id | null } | null
                (the last run that reached it),
              "staff_fields": [field] (the fields staff changed; a run does not overwrite them),
              "proposals": [MapProposal], "edited_by": string | null, "edited_at": time | null,
              "created_at", "updated_at", "version": int (the map's version at its last change) }
MapAction   { "label" (the control's, as the app shows it; what names the action on its entry,
              whatever its case), "kind": "menu" | "button" | "tab" | "tile" | "row" | "link" |
              "shortcut", "to": slug | null (the entry it leads to; null: it stays on its entry,
              or nobody took it yet), "state": string | null (the state it leaves that entry in,
              named: "saved as a draft"), "changes_data": bool (it saves, submits, deletes,
              approves, sends), "condition": string | null (what a person must know before it
              works), "status": "seen" | "stale", "status_reason": string | null,
              "seen": { "at", "item", "survey" } | null (the last run that saw it there) }
MapProposal { "field", "value" (the field's type; `actions` is [ActionEdit], whole), "item": key
              | null, "survey": id | null, "at" }
              (what a run saw of a field staff changed, beside staff's value)
EntryEdit   { "title"?, "kind"?, "area"?, "parent"?, "step"?, "url"?, "menu"?, "summary"?,
              "notes"?, "fields"?, "actions"?: [ActionEdit], "shortcuts"?, "api"? } A field left
              out stays; "" or [] clears it (never the title). `actions` is the whole list: an
              action left out is removed, one kept keeps what runs saw of it. Clearing `parent`
              clears `step`.
ActionEdit  a label alone ("Export": a button that leads nowhere known), or { "label",
              "kind"? (button), "to"?: slug, "state"?, "changes_data"? (false), "condition"? }
MapFlow     { "slug", "title", "summary": string | null, "steps": [MapFlowStep],
              "status": "seen" | "stale" (stale: a step no longer holds),
              "walked": { "at", "item": key | null } | null (the verify that last walked it, and
              the item it walked it for), "staff_fields": [field] ("title", "summary", "steps"),
              "proposals": [MapProposal], "edited_by", "edited_at", "created_at", "updated_at",
              "version" }
MapFlowStep { "entry": slug (the screen the step happens on), "entry_title": string | null (null:
              it is no longer in the map), "action": label | null (the action of that entry it
              takes), "note": string | null (what is done when no action is taken, or what to
              mind), "kind", "to", "state", "changes_data" (the action's, from the map; null,
              null, null, false without one), "stale": string | null (why the step no longer
              holds: its entry or its action is stale, or not in the map) }
FlowEdit    { "title"?, "summary"?, "steps"?: [{ "entry", "action"?, "note"? }] } A field left
              out stays; "" clears the summary; `steps` is the whole list.
BacklogItem { "label" (what it is called where it was seen), "where": string | null (a menu, or a
              screen and its control), "reason": string | null (why it was not opened) }
MapChange   { "id", "version", "entry": slug | null, "flow": slug | null (one of the two),
              "kind": "created" | "updated" | "seen" | "stale" | "proposed" | "edited" |
              "accepted" | "dismissed" | "marked" | "deleted",
              "fields": { field: value } (what it set; a deleted one's last content; a `seen` or
              `stale` of one action is `{ "action": label, "reason"? }`),
              "by": string | null (the staff member), "item": key | null, "survey": id | null, "at" }
Survey      { "settings": SurveySettings (with its defaults), "schedule_text": string (in words;
              "" by hand only), "next_at": time | null, "last": SurveyRun | null,
              "browser": bool (a connection is granted to verify) }
SurveySettings { "schedule"?: "m h dom mon dow" | null (none: by hand only),
              "timezone"?: IANA name (UTC), "model"?: string (claude-sonnet-5-5),
              "effort"?: effort (medium), "max_usd_micros"?: int > 0 (5000000),
              "max_turns"?: int (150), "timeout_seconds"?: int (3600),
              "queue_seconds"?: int (3600), "runner_labels"?: [string] | null (the labels
              a survey's runner needs; null, never set: the workflow's verify step's, since a
              survey reaches stage as verify does, and none when it has no verify step or its
              step names none; []: any runner that takes tasks) }
SurveyRun   { "id", "project": slug, "status": "queued" | "running" | "done" | "failed" | "expired" |
              "skipped", "trigger": "schedule" | "manual", "started_by": string | null,
              "summary": string | null (with "N seen and not opened yet…" when it left a
              backlog), "report"?: Markdown | null (only from /feature-surveys/{id}),
              "cause": string | null, "seen": int, "added": int, "stale": int, "proposed": int,
              "not_opened": int (the backlog it left), "cost_usd_micros", "created_at",
              "started_at": time | null, "finished_at": time | null }
```

- **What a run reports** is `feature-map/v2` (`schemas/feature-map.v2.json`): `{
  "schema": "feature-map/v2", "screens": [ScreenObservation], "flows"?: [FlowObservation] }`, at
  most 200 screens and 20 flows. A screen is `{ "slug", "reached": bool, "reason"?, "title"?,
  "kind"?, "area"?, "parent"?: slug, "step"?, "url"?, "menu"?, "summary"?, "notes"?, "fields"?,
  "actions"?: [{ "label", "kind"?, "to"?: slug, "state"?, "changes_data"?, "condition"?,
  "stale"?: why }], "shortcuts"?, "api"?, "screenshot"?: a picture's file name among the run's
  }`. A screen not reached as the map describes it carries only its slug and `reason`; an action
  that no longer works as the map says carries only its label and `stale`; one the run saw and
  did not take says neither `to` nor `state`. A flow is `{ "slug", "title"?, "summary"?,
  "steps": [{ "entry": slug, "action"?: label, "note"? }] }`, 1 to 40 steps, each with an action
  or a note. `notes` may be empty: it then says nothing (every other text given must hold one).
  Labels, never values: no data a run saw on a screen. `feature-map/v1`
  (`schemas/feature-map.v1.json`) is still read, from an older runner: its screens
  have no `kind`, `parent` or `step`, its `actions` are labels (each a button that leads nowhere
  known), and it has no flows. Nothing writes it any more.
- **Read leniently.** The formats are strict, and the board reads a run's file or report for
  what holds of it: a screen is refused only when what identifies it does not hold (its slug,
  `reached`, and `reason` when it was not reached), and anything else of it that does not hold
  (too long, another shape, a field the format does not have) is left out of that screen and
  named in `left_out`. A list keeps the entries that hold; a menu path is kept whole or not at
  all; an action keeps what holds of it, and one that is stale without saying why is left out;
  a flow is refused when its slug or a step does not hold. A file that is no report (not JSON,
  another `schema`), or of which no screen holds, changes nothing.
- **How it merges**, in one transaction with the change log. A reached screen of a new slug is a
  new entry (left out without a `title`); a reached entry is `seen` again, its `seen` the run's,
  and each field the run gave (empty `notes` count as not given) takes the run's value unless
  staff changed it: then a different value is kept as a proposal beside staff's, which stays. A
  survey's lists of fields, shortcuts and API calls replace an entry's (it sees a whole screen);
  a verify's add to them (its steps see part of one). **Actions are added to by every run and
  never dropped by one that did not name them**: a run sees a screen in one state, and a control
  shown only in another is not gone. An action the run names takes what the run said of it and
  is `seen` by that run; what it did not say (where an action it did not take leads) stays. One
  it reports `stale` is stale with why, until a run takes it again. An action that leads to a
  slug the map does not have keeps no lead, and is said; a `parent` that is not an entry, that
  lives in the screen or is 8 deep is left out with its `step`, and said. A screen not reached
  makes its entry `stale` with the run's reason and changes nothing else; an unknown one is left
  out. The screenshot is the latest run's. A flow of a new slug is a new flow (left out without
  a `title`); a known one is `walked` again by that run's item, and its title, summary and steps
  take the run's unless staff changed them (then a proposal). The map's version grows once per
  run that changed something. Entries, actions and flows a run did not name stay as they are.
- **Verify feeds it.** A verify artifact of an item of the project that attaches
  `feature-map.json` is merged in the artifact's transaction, whatever its verdict; one that is
  no report, or of which no screen holds, stays a file of the artifact and is named in a
  `feature_map_refused` org event (`problems`), the others in `feature_map_observed` (`{
  project, item, job, seen, added, stale, proposed, flows, left_out? }`). The runner writes the
  file from the agent's `feature_map` answer; a session's `thrumctl submit --feature-map-file`
  attaches it.
- **What a job carries** (`job/v3` `feature_map`): for verify, spec and
  plan, the map at the lease, its entries and flows in full when they fit in 12,000 characters,
  else the flows most like the item (its words against a flow's slug, title and summary, and
  the screens it walks) in full, in at most a third of the room, with the entries they walk,
  then the entries most like the item (its labels against an entry's area; its words against an
  entry's slug, title, area, menu and path) in full, and a line for each other entry (`index`:
  `{ slug, title, parent?, url?, status }`) and flow (`flow_index`: `{ slug, title, status }`),
  `omitted` counting what did not fit; for build, only the entries and flows like the item, in
  full. None when the project's map is empty (or, for build, nothing is like the item). An
  entry carries `kind` (left out for a page), `parent`, `step` and its `actions`, each a label
  alone when nothing more is known of it, else `{ label, kind?, to?, state?, changes_data?,
  condition?, status?, stale_reason? }`; a flow `{ slug, title, summary?, steps: [{ entry,
  action?, note?, stale? }], status, walked_at?, walked_by? }`. **Only for a reader that says
  it reads them**: a runner whose lease says `"flows": true`, a session whose claim does. Any
  other gets the map as the first version carried it: no `kind`, `parent` or `step`, actions as labels,
  no flow.
- **A survey** walks the project's app with the browser, looking only: it opens every screen,
  tab, tile, form and dialog, and one record of each list, closes each without saving, and
  reports the screens and the actions that do not change data (a control that does is listed
  as an action it did not take). It explores first: the backlog, then what no survey opened,
  then the map's entries as a checklist. It is a board task of kind `feature_survey` for a
  runner whose lease says `"tasks": true, "surveys": true, "flows": true` (and `"mcp_commands":
  true` when the browser is a command) and whose labels cover the settings' `runner_labels` (never set: the verify step's):
  staff start one, or the background tick when the settings' schedule is due (a scheduled one
  is `skipped` while the last is queued or running or the cap is reached). Its lease carries the
  connections granted to verify and, in `env`, the secrets granted to verify (each delivery a
  `secrets_delivered` org event naming the survey). The payload never holds a value: `{ project,
  project_name, instructions, context: { org?, project? }, backlog: [BacklogItem] (to visit
  first), entries: [{ slug, title, kind, parent, step, url, menu, status, actions: [{ label,
  kind, to, changes_data, status }] }] (at most 500), max_turns, timeout_seconds }`. On the task
  token: `POST /runner/tasks/{id}/files?name=…&media_type=…` (the raw bytes, ≤ 20 MB → `{ name,
  media_type, sha256, bytes }`), then once `POST /runner/tasks/{id}/map` `{ "summary" (1–300
  characters), "report"?: Markdown (≤ 60,000), "map": feature-map/v2 (or v1), "not_opened"?:
  [BacklogItem or a label] }` → `{ "seen", "added", "stale", "proposed", "flows",
  "not_opened"?, "left_out"?: [string] }`. `not_opened` is what it saw a way to and did not
  open: it replaces the map's backlog (at most 200, each a label of 1–120 characters, once per
  label and place; left out, the backlog stays), and a run that leaves one has "N seen and not
  opened yet: the next survey starts with them." added to its summary. `left_out` names
  everything it could not use: a field that did not hold, a screen new without a title or not
  reached and not mapped, a screenshot it did not upload (the screen stays), a flow (a survey
  walks none). 422 lists every problem when the summary or the report does not hold, or no
  screen of the map does; 409 once it reported. Then `POST …/finish`. Its spend counts in the
  month's.

### Features

What a product says it does, defined in its own repositories: `.thrum/features/<slug>.md`, one
feature per file in `feature/v1` (frontmatter `id`, `title`, `area`, `screens?`; an H1 equal to
the title; one paragraph; the sections `Sub-features`, `How to get to it (user POV)`, `Driving
it`, `Proof`, `Gotchas`), beside the index `.thrum/features/README.md` (its `## Features` lists
`- [Title](./slug.md) one line`). `crates/thrum-protocol/src/feature.rs` holds the rules;
`schemas/feature.v1.json` the frontmatter's schema; `schemas/examples/feature.statement-totals.md`
an example. The board reads them from each project repository's **default branch** through
the org's GitHub App installation on its owner, else `THRUM_GITHUB_TOKEN`: on a `push` to the
default branch (the org's webhook or the app's: the answer's `features` says what it read), on
staff's refresh, and when staff read the features and a repository was not read within the
hour. A read that fails keeps the last good features and records the error on the repository's
source. A file with problems is not used; its problems are listed, each with its line. Staff
only (403 for anyone else), as the map.

| Method | Path | Token | Body | Returns |
|---|---|---|---|---|
| GET | `/orgs/{key}/projects/{slug}/feature-map/features` | staff | — | `Features`, read again first when a repository with a GitHub name was not read within the hour |
| POST | `/orgs/{key}/projects/{slug}/feature-map/features/refresh` | staff | `{}` | `{ "refreshed": [{ "repository", "outcome": "read" \| "unchanged" \| "failed" \| "skipped", "error"?, "sha"?, "features": int }], "features": Features }`: every repository with a GitHub name read now |
| PUT | `/orgs/{key}/projects/{slug}/feature-map/upkeep` | staff | `SurveySettings` (the survey's type, kept apart) | `Upkeep`; 422 lists every problem as for the survey's settings |
| POST | `/orgs/{key}/projects/{slug}/feature-map/upkeeps` | staff | `{}` | 202 `UpkeepRun`, queued. 409 while the project's last upkeep is queued or running, or the org's monthly cap is reached; 422 when no repository of the project has a GitHub name |
| GET | `/orgs/{key}/projects/{slug}/feature-map/upkeeps` | staff | — | `[UpkeepRun]` without `report`, newest first, at most 30 |
| GET | `/feature-upkeeps/{id}` | staff | — | `UpkeepRun` with its `report`; 404 for another org's |
| GET | `/items/{key}/features` | staff | — | `ItemFeatures`: what the item's approved spec (a part's item's) names of the project's features, what each verify run of it reported, and what its verify waits for; 404 for an item the caller cannot see, 403 for anyone but staff |
| GET | `/orgs/{key}/projects/{slug}/feature-map/features/{id}` | staff | query `repository`? (needed when two repositories define `id`: 409 without it) | `Feature` with `text`, `parsed`, each sub-feature's `history` and the `notes` verify runs proposed; 404 for no such feature |

```
Features    { "project": slug, "project_name", "sources": [FeatureSource] (one per repository
              of the project, by name), "features": [Feature] (by area, title, repository),
              "upkeep": Upkeep,
              "counts": { "features", "with_problems" (files not used), "proved", "failed",
                          "unreachable", "not_run" (sub-features by their last result),
                          "untested" (no result yet) } }
FeatureSource { "repository", "github_full_name": string | null, "branch": string | null,
              "sha": string | null (the default branch's commit read), "read_at": time | null,
              "trigger": "push" | "refresh" | "lazy" | null, "error": string | null (the last
              read's; the features read before stand), "error_at": time | null,
              "readme_problems": [Problem], "ignored": [string] (files not read and why) }
Feature     { "repository", "id": slug, "path": ".thrum/features/<slug>.md", "url": string | null
              (the file on GitHub at `sha`), "title" (the slug when the file has problems),
              "area": string | null, "summary": string | null, "screens": [{ "slug", "title":
              string | null (null: the map has no such entry, also a warning) }],
              "sub_features": [SubFeature], "entry_points": [string], "problems": [Problem],
              "warnings": [string] (the index does not list it; a screen the map lacks),
              "sha", "read_at",
              "text"?, "parsed"?: the parsed sections, "notes"?: [{ "kind": "gotcha" | "drift",
              "text", "item": key | null, "at" }] (only from …/features/{id}) }
SubFeature  { "id", "text", "last": FeatureResult | null, "last_proved": { "at", "item": key |
              null } | null, "history"?: [FeatureResult] (newest first, at most 10; only from
              …/features/{id}) }
FeatureResult { "sub_feature", "status": "proved" | "failed" | "unreachable" | "not_run",
              "at", "item": key | null, "artifact_id": uuid | null, "entry_points": [string],
              "evidence": [{ "name", "media_type", "bytes" }] (the artifact's files:
              `/artifacts/{artifact_id}/files/{name}`), "requests": [string], "second_view":
              string | null, "reason": string | null }
Problem     { "line": int (from 1; 0: the file as a whole), "message" }
Upkeep      { "settings": SurveySettings (with its defaults), "schedule_text", "next_at": time |
              null, "last": UpkeepRun | null, "browser": bool (a connection is granted to
              verify) }
UpkeepRun   { "id", "project": slug, "status": "queued" | "running" | "done" | "failed" |
              "expired" | "skipped", "trigger": "schedule" | "manual", "started_by": string |
              null, "outcome": "clean" | "changed" | "blocked" | null (once it reported),
              "summary": string | null, "report"?: Markdown | null (only from
              /feature-upkeeps/{id}), "pull_requests": [{ "repository", "url", "branch" }] (the
              draft pull requests it opened, never merged), "findings": [{ "feature"?,
              "repository"?, "text", "source"? (a path in the repository) }] (regressions and
              uncovered surfaces, for staff to file), "cause": string | null, "cost_usd_micros",
              "created_at", "started_at": time | null, "finished_at": time | null }
ItemFeatures { "named": [{ "id", "repository": string | null, "change": "add" | "change" |
              "remove" | "uses", "sub_features": [string] (empty: all), "title": string | null
              (null: no repository defines it) }], "runs": [{ "artifact_id", "at", "results":
              [FeatureResult + { "feature", "repository" }], "notes": [{ "feature",
              "repository"?, "kind", "text" }], "left_out": [string] }] (newest first, at most
              20), "deploy": DeployWait | null ("The doctor") }
```

- **An upkeep** is a board task of kind `feature_upkeep`, for a runner whose lease says
  `"tasks": true, "upkeeps": true` and whose labels cover the settings' `runner_labels` (never
  set: the verify step's), started by staff or when its schedule is due (a scheduled one is
  `skipped` while the last is queued or running, the cap is reached or no repository has a
  GitHub name). Its lease carries verify's connections and secrets (each delivery a
  `secrets_delivered` org event naming the upkeep). The payload: `{ project, project_name,
  instructions, context, repositories: [{ name, url, github }], features: [{ repository, id,
  path, title, problems }], max_turns, timeout_seconds }`. On the task token, once: `POST
  /runner/tasks/{id}/upkeep` `{ "outcome": "clean" | "changed" | "blocked", "summary" (1–300),
  "report"?: Markdown (≤ 60,000), "pull_requests"?: [{ repository, url, branch }] (a changed one
  names at least one, no other names any), "findings"?: [{ feature?, repository?, text,
  source? }] }` → `UpkeepRun`; 422 lists every problem, 409 a second time.
- **What a job carries** (`job/v3` `features`), only for a reader that says it reads
  them (a runner's lease or a session's claim with `"features": true`): for verify, spec, plan
  and build, `{ named: [JobFeature], index: [{ repository, id, title, area }], readme: [{
  repository, text }], omitted? }` within 12,000 characters. `named` are the features the item's
  approved spec (a part's item's) names, in full: `{ repository, id, title, area, path, sha,
  text (the whole file), change?, prove: [sub-feature] (the spec's, else all; none for
  `remove`), last: [{ id, status, at, item? }] }`; before a spec, plan and spec get the three
  most like the item (its words against the feature's) with no `change`. `index` is a line for
  each other feature, `readme` the repositories' indexes for verify. A file with problems is
  not used. None when no feature holds.
- **A spec names what it touches** (`artifact/v3` `features`, a passing spec only, at most 40):
  `[{ id, repository?, change: "add" | "change" | "remove" | "uses", sub_features? }]`.
- **What verify proved** (`feature-results/v1`, `schemas/feature-results.v1.json`): the file
  `feature-results.json` a verify artifact attaches, `{ schema, features: [{ id, repository?,
  sub_features: [{ id, status: "proved" | "failed" | "unreachable" | "not_run", entry_points?,
  evidence?: [file name], requests?: [request id], second_view?, reason? }] }], notes?: [{
  feature, repository?, kind: "gotcha" | "drift", text }] }`; `proved` needs evidence, `failed`
  and `unreachable` a reason. The board keeps, in the artifact's transaction, each result of a
  feature the job named (its evidence the artifact's files it names) and the run's notes; what
  it leaves out is the run's `left_out`. The runner writes the file from the agent's
  `feature_results` and makes the verdict follow it: a named sub-feature `failed` fails the run,
  a pass with one not proved is `needs_human`; a session's `thrumctl submit
  --feature-results-file` does the same.
- **The review checks the feature files.** The runner parses every `.thrum/features/*.md` a
  pull request adds or changes at its head (the whole directory, so an index that lists a
  missing file counts) and adds each problem as a `major` finding, which fails a passing
  review and, with `auto_fix`, sends the work back to build.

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
- **So does leaving their column**. An item that closes drops every open decision of
  it ("the item closed"); an item that leaves a column, by any move, drops the open decisions of
  that column's stations that do not run in the column it enters ("the item left review"). The
  release's stay while the item is in Ship, the sort's until it closes. Each drop is
  `decisions_dropped` on the timeline; a later run that still needs an answer asks again.
- **Answered in the session**. A decision of an artifact from a person's session may
  carry `answered: { "answer", "note"? }`: an option's label as offered, or the person's own
  words when `other` allows them. The board keeps it answered from the start, by the person who
  claimed the job (`decision_answered` with `in_session: true` and `station`); it blocks
  nothing and is not in `decisions_open`. A runner's artifact (or one answering a job nobody
  claimed) carrying one is 422.
- **The next stations read the answers.** Every job carries the item's answered decisions, a
  part's parent's included, oldest answer first (`job/v3` `decisions`); the runner's prompt
  lists them under "Decisions made".
- **Lessons.** `lesson: true` proposes a lesson for the station that asked (status
  `proposed`, timeline `lesson_proposed`): `When asked "<question>", choose: <answer>.`, then
  the note. Staff accept or reject it like any other.
- **The sort's.** A passing sort asks an open decision for each label group it is
  unsure of. It waits for nothing; answering it sets the label as staff ("Sort").
- **The sort's settle themselves**. One that nobody answered within the sort file's
  `settle_after_hours` (default 48, 0 never) is answered by the board, within a minute or so of
  falling due, with its recommended option: `status` `answered`, `answer.settled` true,
  `answer.by.name` null, the timeline's `decision_answered` with `settled: true` (actor
  `system`), and the label set by the board (`labels` with `"by": "settled"`, the group). The
  group is not pinned: a later sort or staff may change the label. No example is kept for tuning
 , nor a confirmation when the item closes; a person's later change of the label is a
  correction as for any label the board set. While open, such a decision carries `settles_at`
  and is left out of `decisions_open`, so the apps list it apart. No other decision settles: the
  sort asks no priority or complexity, and a station's or the board's other decisions need a
  person.
- **Parts.** A decision belongs to the item or part its station ran on: a part's build asks on
  the part (`GET /items/AC-11.1`, answered at `/items/AC-11.1/decisions/{id}/answer`), and the
  org's list names the part's key.

### Driven from a session

- **A drive.** Staff drive an item from their own Claude Code session: `POST /items/{key}/drive`,
  or `"drive": true` when filing it (staff only; refused on an epic), in the filing's
  transaction. While it holds, `POST /runner/lease` gives no runner the item's jobs nor its
  parts', and no GitHub Actions run is dispatched for them; a job asked by id still goes. The
  workflow is unchanged: the jobs queue as for any item and the driver claims and answers them
  (`thrumctl post` does both, or answers a job the session claimed when it started the work, so
  the apps show the station running meanwhile). A job a runner held when the drive began stays
  with it.
- **`Item.driven`**: `{ "by": name, "since", "until" }` for staff while it holds, else `null`
  (always `null` for reporters and testers, and for an epic). A part shows its item's.
- **A lease.** `until` is four hours after the driver's last work on the item: a claim, a
  heartbeat, an accepted answer, a move. Past it the board's tick ends the drive
  (`drive_lapsed`, actor `system`, with `by`, `since`, `idle_seconds`) and the runners take its
  queued jobs. `drive_started` (`until`) when one begins, `drive_released` (`by`,
  `given_back`) on a release.
- **A release gives the driver's claims back**. The jobs of the item and its parts
  that the driver's session holds go back to `queued`, unclaimed, the claim's attempt not
  counted, each with `job_requeued` (`job_id`, `station`, `given_back: true`); the runners'
  lease takes them at once. A runner's lease and another person's claim stay. A lapse needs
  no such step: every claim and heartbeat renews the drive, so a claim never outlives it.
- **The check, the review and the verify run fresh**: `thrumctl run KEY STATION --here`
  claims the job and runs it on the driver's machine with the runner's code, and its artifact says
  `runner.fresh`. `merge_after_review` leaves the merge of what a session checked or reviewed to
  staff.
- **One person.** 409 `<name>'s session drives AC-1; they release it, or it lapses` for another;
  any staff member may release it.

### Epics

- **What an epic is.** An item of kind `epic`, filed by staff in one project, with a title and a
  body (the goal, the scope, what "done" means). It takes a number from the org's sequence
  (`AC-25`), runs **no stations** (no job is ever queued for it, a runner never leases one,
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
  `PUT /me/epic-board` `{ "in_columns": { "AC-25": false } }` (1 to 200 keys; every key must be
  an epic the caller reads, else 422 listing each bad key as `"<key>: no epic you can read"`, in
  the order sent, and nothing is stored). It is a view preference: no timeline entry, no event.
  The apps filter the board to one epic (`?epic=AC-25` in their address) or to items in no
  epic from the list they hold, and colour each epic by its key's number modulo six slots.
- **A flat board.** `GET /me/board` says whether the reader flattened the whole
  board, `PUT /me/board` `{ "flat": true }` sets it: the apps then draw no epics lane and every
  member is a card in its column, tagged, whatever `in_columns` says (kept for when flat is off).
  Picking an epic (`?epic=AC-25`) shows that epic as before. A view preference: no event.
- **Finished work.** The apps and `thrumctl board` leave out done and won't do epics
  (but the one chosen with `?epic=`) and items whose `closed_at` is more than the org's
  `closed_days` ago, from the list they hold; a finished epic's members then stand in their
  columns. "Show closed" (`?closed=all`, `thrumctl board --closed`) shows everything. The list
  itself is unchanged.
- **Jobs.** Every job on a member carries the epic in `job/v3` `epic`: `{ key, title, goal,
  members: [{ key, title, state }] }`, `goal` being the epic's body and `members` the other
  members; a job on an item in a space lists only that space's members. A part's job
  carries its item's epic. The runner's prompt shows it under "## Epic".

### Saved views

- **A view is a name over the board's filters**, shown as a tab above the board. `filter` holds
  the board's address parameters by key, each a non-empty string of at most 500 characters:
  `closed`, `epic`, `kind`, `label`, `needs`, `priority`, `q`, `sort`, `state`, `view`
  (`board` or `list`), `space` (a space's id, `internal` for the items in no space, or `all`)
  and `project` (a project's slug, or `all`). Any other key is 422. The board does not read the values beyond `space`, `project`
  and `view`: the apps apply them as they apply their address.
- **Whose.** Every member keeps views of their own (at most 40 per org). Staff also share views
  with the org's staff (`shared`, no owner, at most 40 per org); reporters and testers neither
  read nor make shared views, and their filters take no `space` (they see their own). A
  person's own view is theirs alone: staff neither read nor change it, and a view the caller may
  not change is 404, never 403.
- **Names** are trimmed, 1 to 60 characters, unique without regard to case in their strip (the
  person's own, or the org's shared); a taken one is 409.
- **The board keeps them in step**: a project's new slug replaces the old one in every view
  that names it; a removed space or project becomes `all` there.
- A view preference: no event, no timeline entry; jobs, needs-you and insights never read it.
- **The apps put the space and the project in the board's address** (`?space=<id>|all`,
  `?project=<slug>|all`), so a view or a link names them; without them the board shows what
  the device chose last. A view's tab stays active while the reader narrows further
  (`?tab=<id>`), marked as changed until saved again. Staff pick a space (or Internal) on the
  board only, hidden while the active tab names one; the account menu no longer holds it.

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
  ("Closed as a duplicate of AC-4: …", or the won't do ruling and its reason). Closed as done:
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
  not asked before (key `duplicate-of-<key>`; a dropped one is asked again): "AC-9 may
  duplicate AC-4 (internal): <title>. Is it the same problem?", options "Same problem: close
  AC-9 as its duplicate" (as the `PUT`) and "Different problem" (nothing). It proposes no
  lesson (422 with `lesson`). A station's own blocking decisions rerun it once they are
  answered, whatever board decisions stay open.

### Parts

- **Parts are rows.** A part's key is its item's key and its number, `AC-11.1`; it never takes
  a number from the org's counter, so the next item is still `AC-12`. Lists show items only;
  the parent's `parts` are its rows. A part keeps its own state, pull request, build, check and
  review, and `GET /items/AC-11.1` reads it. Its branch is `thrum/ac-11.1`; the job says it (`item.branch`).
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
  to Build, ready for review to Review, a new head starts the Review column again (outside
  Review, it runs a check that held). Reading the same state again does nothing, and a
  head a webhook already brought is not new: the webhook records each pull request's head for
  the sync.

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
  pull request, so a build's branch (`thrum/ac-11.1`) needs no key the case-exact scan reads.

### Waits a station declares

- **The answer.** A passing plan or spec (`artifact/v3`) may carry `waits_for: [{ key, until,
  reason }]`, at most 10: the other items of the org (or their parts) whose work this item
  builds on and that is not there yet, `until` being `merged`, `verified` or `released` (never
  `stack`), and `reason` one line of what this item needs of it (required, at most 300
  characters). Never the item itself or one of its parts, and no key twice; any other station or
  verdict carrying it is 422, with every problem listed.
- **Applied as a link.** In the artifact's transaction, each wait becomes an `item_blockers` row
  as staff's `POST /items/{key}/blockers` makes, set by the agent: `blocked_by[].set_by` is
  `{ "kind": "agent", "station" }` and `reason` the station's, the timeline's `blocked` carries
  `station`, `artifact_id` and `reason`. Staff drop it with `POST /items/{key}/unblock`, as any.
- **Never refuses the artifact.** A wait the board cannot apply (no such item in the org, an
  epic, the item's own part, two items that would wait for each other) is said on the timeline
  as `wait_refused` with `why`; the plan or spec stands and its other waits are applied.
- **A station's waits are its own.** A later passing run of the same station replaces what its
  earlier runs declared: a link it no longer names is dropped (`unblocked`, actor `agent`,
  reason "the plan no longer names it"). The plan's and the spec's are kept apart, and a link
  staff made, or changed with `POST …/blockers`, is staff's and is never touched.
- **Parts wait with their item.** A link on a split item holds each part's build beside the
  part's own links: the part is `blocked`, its `blocked_by` lists the inherited link with `via`
  (the item's key), its build is not queued and a claim of it is 409 with the reason. When the
  blocker gets there or the link is dropped, the builds of the parts nothing else holds are
  queued. This holds for a link staff made too.
- **Who reads what.** `set_by`, `reason` and the entries a station's wait writes are staff's: a
  reporter or tester reads the bare link (`key`, `title`, `state`, `until`, `reached`), as before.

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
  listed in one 422. `docs/examples/sort-example.json` is AC's.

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
                                         run waits for its drafting call),
               "settle_after_hours"?: int (0–720, default 48: how long a label decision
                                      waits for staff before the board settles it; 0 never) }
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
  skip it meanwhile). By hand: `POST /items/{key}/sort`, `thrumctl sort run AC-12`. Epics and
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

- **Part keys.** A part's key is its item's key and its number, `AC-11.1`; `v3` documents carry
  it wherever a key appears (`item`, `part_of`, `parts`, `blocked_by`, `related`). `v2` keys are
  plain.
- **`artifact/v3`.** `next: { model?, effort? }`, on a passing artifact only: what it asks of the
  next station on the item. A spec's `parts[].after` is `[{ part, wait }]`, `wait` being `stack`
  (the default) or `merged`; `parts[].thinking: { model?, effort? }` is that part's build. A
  `v2` part's `after: [int]` reads as `merged` waits. `decisions: [{ id, question, why?,
  options: [{ label, effect?, recommended? }], other? }]`: `id` kebab-case and
  unique in the artifact, every text non-empty, 1 to 6 options and at least 2 unless `other`
  (default `true`) allows an answer of one's own, at most one recommended, at most 10
  decisions; only on a `needs_human` artifact or a passing plan or spec. `findings: [Finding]`, a review's only, at most 100: a passing review lists no blocking or major one that
  counts (confirmed or unverified), a failing one that lists findings at least one;
  `verification` only on a blocking or major one, never from a `session` runner that is not
  `fresh`; `locations`, at most 30, no place twice. `previous_findings: [{ finding, status, reason? }]`, a review's only, at most 100: one status for each of its job's `last_review.findings`, a
  mismatch otherwise ("The review's fix loop"). `duplicate_of: item key`, a
  triage's only, with verdict `fail` or `needs_human`, never a part's key, and one of the
  job's `related` items (a mismatch: refused). `waits_for: [{ key, until, reason }]`,
  a passing plan's or spec's only, at most 10: what the item's build waits for ("Waits a station
  declares").
  `station.kind` may be `sort` and `runner.kind` `board`, together only: the board writes a
  sort's artifact itself. `v2` names neither, and no `v2` workflow places `sort`.
  `pull_requests: [{ url, repository, head_sha, base, contract_files? }]`, a check's
  or a review's only, at most 20, written by the runner: each pull request it checked out, the
  commit it read and the branch it targeted, and for a review the contract files the runner
  found, `{ "found": "touched", "files": [path] }`, `{ "found": "no_list" }` or
  `{ "found": "unknown", "reason" }` ("Merge after review").
  `cause`, on an `error` artifact only: `agent_sign_in`, `disk_full`,
  `repository_access`, `model_provider` (the runner's trouble), `time_budget`, `dollar_budget`
  (the run's budget).
- **`job/v3`.** A repository's `base` (the branch to build on and target); `item.branch` (the
  branch the build commits to); `part_of.stack`, `parts[].stack` and `siblings[].stack`
  (`{ index, size }`, a part's place in its repository's stack) and `part_of.behind`;
  `blocked_by[].until` may be `stack`; `station.chosen_by` (`step`, `artifact`, `sort`, `staff`) and
  `station.capped` (an artifact asked above the step); `decisions: [{ station, question,
  answer, note? }]`, the item's answered decisions, oldest first; `epic: { key, title,
  goal, members: [{ key, title, state }] }`, the epic the item (a part's item) belongs to, with
  its other members; `follows_up: { key, title, state, outcome?, released_version?,
  links, spec_summary? }`, the shipped item a follow-up points at; `auto_fix:
  { rounds, max_rounds }` on a review job in a project with `auto_fix`;
  `last_review: { artifact_id, findings?, heads? }` on a review job whose `auto_fix.rounds` is 1
  or more;
  `agent_resolves_conflicts: true` on a build job in a project with it;
  `fix_without_spec: true` on a build job of an item that has no approved spec, links a pull
  request and is sent back with feedback, work built elsewhere being fixed ("The
  review's fix loop"); `continues:
  artifact id`, one of the readable artifacts: the run of this station that stopped at its budget,
  which this one carries on from with a larger `budget`;
  `feature_map: { version, entries: [MapEntry], index: [{ slug, title, parent?, url?, status }],
  flows?: [MapFlow], flow_index?: [{ slug, title, status }], omitted? }`, the project's feature
  map for verify, spec, plan and build ("Feature map"; a job's `MapEntry`
  is the API's without its provenance: `stale_reason`, `seen_at`, `seen_by` as the item's key
  or `survey`, and each action a label alone or `{ label, … }`; what later versions added only when
  the lease or the claim says `"flows": true`).
- **Today.** The board hands out `job/v3` (a job queued before stays `job/v2`) and accepts
  `artifact/v2` and `artifact/v3`; the runner and `thrumctl` answer in the job's version and
  build on `item.branch` when it is given.
