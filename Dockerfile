# The board service image: `thrum` plus the web app it serves at `/`. Builds from source with
# nothing but Docker:
#
#   docker build -t thrum .
FROM docker.io/library/rust:1-slim-trixie AS server
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential clang cmake perl pkg-config
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p thrum-server

FROM docker.io/library/node:24-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-fund --no-audit
COPY web .
# The app's type check reads the schema examples its test fixtures are built from.
COPY schemas ../schemas
RUN npm run build

FROM docker.io/library/debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /var/lib/thrum --create-home thrum

COPY --from=server /src/target/release/thrum /usr/local/bin/thrum
COPY --from=web /src/web/dist /usr/share/thrum/app

ENV THRUM_BIND=0.0.0.0:8080 \
    THRUM_APP_DIR=/usr/share/thrum/app \
    THRUM_FILES_DIR=/var/lib/thrum/files

USER 10001
WORKDIR /var/lib/thrum
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/thrum"]
CMD ["serve"]
