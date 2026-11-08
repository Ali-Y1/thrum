# A sandboxed runner

Use this for stations that read reports from outside your company. A report can try to steer an agent,
and a building station can run the repository's own code, so assume that code may be hostile.

| What it does | What that limits |
|---|---|
| One job per container start (`--once`), with its working files in memory | Nothing a run leaves behind reaches the next run |
| A read-only filesystem, no Linux capabilities, no new privileges, a non-root user | A run cannot change the image or gain rights |
| Limits on memory, CPU and processes | A run cannot exhaust the machine |
| Only the variables in `compose.yaml` | The host's other secrets stay out of reach |

**What it does not limit:** a run can still use the network, and it can read the variables you give it.
A station's agent inherits the runner's environment, including `THRUM_RUNNER_TOKEN` and
`THRUM_GITHUB_TOKEN`, so a hostile run could take those too. Give this runner its own board token.
So use a model key and a GitHub token that are limited to this purpose, grant org secrets narrowly, and
block outbound traffic except to the board, GitHub and your model provider if you can. This is a
container, not a virtual machine: for hostile code on a machine that holds anything valuable, run it on
a machine of its own.

## Running it

1. Create a runner in the app and keep its token.
2. Next to `compose.yaml`, create a `.env` with mode 600, holding `THRUM_SERVER`, `THRUM_RUNNER_TOKEN` and
   `ANTHROPIC_API_KEY`, and `THRUM_GITHUB_TOKEN` if builds should open pull requests.
3. `docker compose up -d --build`

The container exits after each job, and with exit code 3 when no job came, and Docker starts a fresh one.
The image has git and Node only: extend the `Dockerfile` with the toolchains your repositories build with.
