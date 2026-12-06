#!/usr/bin/env bash
# Start a disposable three-member replica set on a Linux Docker host.
set -euo pipefail

for port in 27031 27032 27033; do
  docker run --detach --name "siderite-failover-${port}" --network host \
    -e GLIBC_TUNABLES=glibc.pthread.rseq=1 --ulimit nofile=65536:65536 \
    mongo:8 --replSet rs7 --port "$port" --bind_ip 127.0.0.1
done

mongo() {
  docker exec siderite-failover-27031 mongosh --quiet --port 27031 "$@"
}

fail() {
  for port in 27031 27032 27033; do
    docker logs "siderite-failover-${port}" >&2 || true
  done
  exit 1
}

ready=0
for _ in $(seq 1 30); do
  if mongo --eval 'quit(db.adminCommand({ping: 1}).ok ? 0 : 1)'; then
    ready=1
    break
  fi
  sleep 2
done
if [ "$ready" != 1 ]; then
  fail
fi

mongo --eval '
  const members = [27031, 27032, 27033].map(
    (port, _id) => ({_id, host: "127.0.0.1:" + port}));
  quit(rs.initiate({_id: "rs7", members}).ok ? 0 : 1);
' || fail

for _ in $(seq 1 30); do
  if mongo --eval '
    const states = rs.status().members.map(member => member.stateStr);
    quit(states.filter(s => s === "PRIMARY").length === 1 &&
         states.filter(s => s === "SECONDARY").length === 2 ? 0 : 1);
  '; then
    exit 0
  fi
  sleep 2
done
fail
