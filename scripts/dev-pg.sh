#!/usr/bin/env bash
# A Postgres cluster for thrum's development and tests, in user space: .dev/pgdata, port 5440.
#   THRUM_PG_BIN=<dir with initdb, pg_ctl> scripts/dev-pg.sh init | start | stop | status | url
# The migrations need pgvector: `apt install postgresql-16-pgvector`, or without root
# `apt-get download postgresql-16-pgvector && dpkg-deb -x <deb> <root>` into the tree whose bin
# THRUM_PG_BIN names (a PostgreSQL unpacked from its .deb the same way).
# A cluster initialised before the rename has only the superuser cairn: `start` adds
# thrum beside it, so branches from before the rename keep their DATABASE_URL.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PGB=${THRUM_PG_BIN:-${CAIRN_PG_BIN:-$(dirname "$(command -v pg_ctl 2>/dev/null || echo /usr/lib/postgresql/16/bin/pg_ctl)")}}
D=$ROOT/.dev/pgdata
RUN=$ROOT/.dev/run
PORT=${THRUM_PG_PORT:-${CAIRN_PG_PORT:-5440}}
USER=thrum
PASS=thrum_dev
LEGACY_USER=cairn
LEGACY_PASS=cairn_dev
sql() { PGPASSWORD=$2 "$PGB/psql" -h localhost -p "$PORT" -U "$1" -d postgres -tAc "$3"; }
case "${1:-status}" in
  init)
    [ -d "$D" ] && { echo "already initialised: $D"; exit 0; }
    mkdir -p "$RUN"
    echo "$PASS" > "$RUN/pwfile"
    "$PGB/initdb" -D "$D" -U "$USER" --pwfile="$RUN/pwfile" --auth=scram-sha-256 -E UTF8 >/dev/null
    cat >> "$D/postgresql.conf" <<CONF
port = $PORT
listen_addresses = 'localhost'
unix_socket_directories = '$RUN'
max_connections = 200
fsync = off
synchronous_commit = off
CONF
    echo "initialised $D"
    ;;
  start)
    "$PGB/pg_isready" -q -h localhost -p "$PORT" \
      || "$PGB/pg_ctl" -D "$D" -l "$RUN/postgres.log" -w start >/dev/null
    sql "$USER" "$PASS" "SELECT 1" >/dev/null 2>&1 \
      || sql "$LEGACY_USER" "$LEGACY_PASS" "CREATE ROLE $USER SUPERUSER LOGIN PASSWORD '$PASS'" >/dev/null
    sql "$USER" "$PASS" "SELECT 1 FROM pg_database WHERE datname = 'thrum'" | grep -q 1 \
      || PGPASSWORD=$PASS "$PGB/createdb" -h localhost -p "$PORT" -U "$USER" thrum
    echo "up on $PORT"
    ;;
  stop) "$PGB/pg_ctl" -D "$D" stop -m fast >/dev/null && echo stopped ;;
  status) "$PGB/pg_isready" -h localhost -p "$PORT" ;;
  url) echo "postgres://$USER:$PASS@localhost:$PORT/thrum" ;;
  *) echo "unknown: $1" >&2; exit 2 ;;
esac
