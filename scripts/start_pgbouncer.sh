#!/usr/bin/env bash
# Start PgBouncer in transaction mode with prepared statements off (how
# Supabase's port 6543 behaves) in front of the live-test PostgreSQL.
#
#   bash scripts/start_pgbouncer.sh [LISTEN_PORT] [POSTGRES_PORT]
#
# Defaults: listen on 56543, PostgreSQL on 55432 (docker-compose.yml).
# CI passes 6543 5432. The pool has fewer server connections than the
# tests open, so server connections are shared. Stop it with
# `kill "$(cat /tmp/siderite-pgbouncer/pgbouncer.pid)"`.
# Credentials are the compose file's, for local testing only.
set -euo pipefail

listen=${1:-56543}
upstream=${2:-55432}
dir=/tmp/siderite-pgbouncer

if ! command -v pgbouncer >/dev/null; then
  sudo apt-get update -q
  sudo apt-get install -y -q pgbouncer
fi
# The package may start its own instance; it listens elsewhere (6432).

mkdir -p "$dir"
cat >"$dir/pgbouncer.ini" <<EOF
[databases]
* = host=127.0.0.1 port=$upstream
[pgbouncer]
listen_addr = 127.0.0.1
listen_port = $listen
auth_type = scram-sha-256
auth_file = $dir/userlist.txt
pool_mode = transaction
max_prepared_statements = 0
default_pool_size = 3
max_client_conn = 200
ignore_startup_parameters = extra_float_digits
logfile = $dir/pgbouncer.log
pidfile = $dir/pgbouncer.pid
unix_socket_dir =
EOF
echo '"siderite" "siderite"' >"$dir/userlist.txt"

# PgBouncer refuses to run as root.
if [ "$(id -u)" = 0 ]; then
  chown -R postgres "$dir"
  su postgres -s /bin/sh -c "pgbouncer -d $dir/pgbouncer.ini"
elif id postgres >/dev/null 2>&1 && [ ! -w "$dir" ]; then
  sudo chown -R postgres "$dir"
  sudo -u postgres pgbouncer -d "$dir/pgbouncer.ini"
else
  pgbouncer -d "$dir/pgbouncer.ini"
fi

for _ in $(seq 1 30); do
  if PGPASSWORD=siderite psql -h 127.0.0.1 -p "$listen" -U siderite \
    -d siderite -tAc 'SELECT 1' >/dev/null 2>&1; then
    echo "PgBouncer (transaction mode) on 127.0.0.1:$listen"
    exit 0
  fi
  sleep 1
done
cat "$dir/pgbouncer.log" >&2 || true
exit 1
