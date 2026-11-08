# A runner for stations that read outside reports: see README.md here. Build from the repository's root:
#
#   docker build -f deploy/runner/Dockerfile -t thrum-runner .
FROM docker.io/library/rust:1-slim-trixie AS build
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential clang cmake perl pkg-config
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p thrum-runner

FROM docker.io/library/node:24-trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates git \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g --no-fund --no-audit @anthropic-ai/claude-code \
 && useradd --system --uid 10001 --home-dir /home/runner --create-home runner
COPY --from=build /src/target/release/thrum-runner /usr/local/bin/thrum-runner

ENV THRUM_WORK_DIR=/work
USER 10001
WORKDIR /work
ENTRYPOINT ["/usr/local/bin/thrum-runner"]
CMD ["--once", "--checkout"]
