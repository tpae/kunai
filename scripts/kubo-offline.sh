#!/usr/bin/env bash
# Start (or stop) a Kubo node in Docker in offline mode for tests.
#   scripts/kubo-offline.sh start   RPC on 127.0.0.1:5001, gateway on 127.0.0.1:8088
#   scripts/kubo-offline.sh stop
set -euo pipefail
NAME=${KUNAI_KUBO_CONTAINER:-kunai-kubo-test}
IMAGE=${KUNAI_KUBO_IMAGE:-ipfs/kubo:v0.41.0}
RPC_PORT=${KUNAI_KUBO_RPC_PORT:-5001}
GW_PORT=${KUNAI_KUBO_GW_PORT:-8088}
case "${1:-start}" in
  start)
    docker rm -fv "$NAME" >/dev/null 2>&1 || true
    docker run -d --name "$NAME" -p 127.0.0.1:$RPC_PORT:5001 -p 127.0.0.1:$GW_PORT:8080 "$IMAGE" daemon --offline >/dev/null
    for _ in $(seq 1 60); do
      if curl -sf -X POST "http://127.0.0.1:$RPC_PORT/api/v0/version" >/dev/null; then
        echo "kubo offline: rpc http://127.0.0.1:$RPC_PORT gateway http://127.0.0.1:$GW_PORT"
        exit 0
      fi
      sleep 1
    done
    docker logs "$NAME" | tail -20
    echo "kubo did not start" >&2
    exit 1
    ;;
  stop) docker rm -fv "$NAME" >/dev/null 2>&1 || true ;;
  *) echo "usage: $0 start|stop" >&2; exit 2 ;;
esac
