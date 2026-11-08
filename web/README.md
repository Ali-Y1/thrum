# thrum web

The thrum board app in React. It speaks the HTTP API of `../docs/api.md`.

```
npm ci
npm run dev        # http://localhost:5173, the API proxied to THRUM_URL (default http://localhost:8080)
npm run build      # web/dist, for the board's THRUM_APP_DIR
npm run typecheck && npm run lint && npm test
```

| Where | What |
|---|---|
| `src/api/` | `models/` (the JSON of docs/api.md, decoded, one file per feature), `client.ts` (one method per endpoint) |
| `src/shared/session.ts` | who is signed in, the server, orgs and the device's choices; never the session itself |
| `src/app/app.tsx` | hash routes: `/exchange`, `/`, `/items/:key`, `/artifacts/:id`, `/decisions`, `/insights`, `/runners`, `/security`, `/settings/:tab`, `/stations/:station` |
| `src/shared/lib/` | helpers without React: `passkeys.ts` (WebAuthn, base64url by hand), `passwords.ts` (the new-password rule), `idle.ts` (whether anyone is at the app), `files.ts`, `format.ts` |
| `src/features/<feature>/` | one file per screen, with its tests; `features/account/security.tsx` is a person's own account |
| `src/shared/` | what every feature uses: `ui/` (common pieces, dialogs, forms, menus), `providers.tsx` (dialogs, toasts, errors) |
| `src/test/` | the fixtures (the schema examples of `../schemas/examples`) and a fake board |

`app` may import `features` and `shared`, `features` may import `shared`, and `shared` imports neither; ESLint refuses the rest.

A build-time `VITE_THRUM_URL` names another server; otherwise the app talks to the origin it
was served from, which may be changed on the sign-in screen (that server then needs this
origin in `THRUM_CORS_ORIGINS`).

On the board's own origin, which is the normal case, the session is an `HttpOnly` cookie this code
never sees. Against another origin it is a bearer token in memory, so a reload signs out.
`npm run dev` counts as the board's own origin through its proxy. Leave `THRUM_PUBLIC_URL` unset for
that, or set it to `http://localhost:5173`: a write must come from the address it names.
