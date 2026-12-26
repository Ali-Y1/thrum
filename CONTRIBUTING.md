# Contributing

Thanks for helping. For anything larger than a small fix, open an issue first so we can agree on the
direction before you write the code. By contributing, you agree that your work is licensed under the
project's Apache-2.0 license.

## Setting up

You need Rust (1.89 or newer), Node 24, and PostgreSQL with pgvector. The quickest database is a
container, with the credentials `.cargo/config.toml` expects:

```
docker run -d --name thrum-dev-pg -p 127.0.0.1:5440:5432 -e POSTGRES_USER=thrum \
  -e POSTGRES_PASSWORD=thrum_dev -e POSTGRES_DB=thrum pgvector/pgvector:pg16
```

`scripts/dev-pg.sh` runs the same cluster without a container. Tests create and drop one database
each, and they fail rather than skip without it.

## Gates

CI runs these, so run them before opening a pull request:

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd web && npm ci && npm run typecheck && npm run lint && npm test
```

## How the code is laid out

In short, `http/` handles requests, `store/` holds their SQL, and the
feature folders hold the rules. `tests/architecture.rs` fails if `axum` appears outside `http/` or a
query appears inside it. In `web/`, `app` may import `features` and `shared`, and `features` may import
`shared`.

## Rules worth knowing

- A behaviour, policy or format decision gets an ADR in `docs/decisions/` (its README says how) and a
  line in section 14 of `docs/PLAN.md`, in the same pull request, saying what was decided and why.
- An endpoint changes together with `docs/api.md` and `web/src/api`.
- A change to a type in `thrum-protocol` or `thrum-lifecycle` changes `schemas/`: run
  `THRUM_BLESS=1 cargo test -p thrum-protocol --test generated` and commit the diff.
- A change of meaning in a format is a new version beside the old one, never an edit of it.
- An applied migration's file never changes. Add a new migration instead.
- Money is `u64` micro-dollars; no float holds a cost or a budget.
- Validation reports every problem at once, in a stable order.

`CLAUDE.md` holds the full list, and the same rules guide AI assistants working in this repository.

## Commits

Conventional Commits: `<type>(<scope>): <subject>`, with a body saying why. Types: feat, fix, perf,
refactor, docs, test, build, ci, chore, revert. Scopes: `lifecycle`, `protocol`, `schemas`, `server`,
`runner`, `cli`, `plugin`, `app`, `docs`, `repo`.
