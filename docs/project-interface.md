# The project interface

A repository hands thrum its process data under `.thrum/`, and nothing else there is read.
Check a checkout with `thrumctl config check [DIR]`; a review fails a pull request
whose `.thrum/` does not hold.

| Entry | What it holds | Read from |
|---|---|---|
| `config.toml` | the project's settings: `version = 1` (later versions add tables) | default branch |
| `commands` | the commands the build and the check may run, one per line | default branch |
| `contract-paths` | globs of the files that carry the repository's expensive contracts | the pull request's base and the default branch |
| `features/` | one `feature/v1` file per feature, and `index.md` | default branch |
| `review-eval/` | review eval cases, one TOML file each | the checkout given to `eval-review` |

A review or check also takes `CLAUDE.md`, `AGENTS.md` and `.claude/` (at any depth), and what they link to or import, from the
default branch, never from the pull request it judges.

A new entry needs a reader, its name in `thrum_runner::project::KNOWN` and a row here.
