#!/usr/bin/env bash
# Start (or stop) an S3-compatible store (MinIO) in Docker for tests.
#   scripts/minio.sh start     on 127.0.0.1:9100
#                              (a bucket also at http://<bucket>.localhost:9100)
#   scripts/minio.sh stop      and delete what it held
#   eval "$(scripts/minio.sh env)"   the variables the tests and kunai-server read
# With KUNAI_TEST_S3 set, the server and CLI tests keep their blocks there, each
# server in a bucket of its own.
# MinIO no longer publishes images on Docker Hub or quay.io (Dec 2026), so
# this is Chainguard's build of its source, pinned by digest.
#   KUNAI_MINIO_BIN=<path>     run this program and no container, where the
#                              image's registry cannot be reached:
#     go install github.com/minio/minio@v0.0.0-20260212201848-7aac2a2c5b7c
set -euo pipefail
NAME=${KUNAI_MINIO_CONTAINER:-kunai-minio-test}
IMAGE=${KUNAI_MINIO_IMAGE:-cgr.dev/chainguard/minio@sha256:c993248207127cc1e7d551822093bfc1c23b11b23fa27dea9b97544de95571b7}
PORT=${KUNAI_MINIO_PORT:-9100}
DIR=${TMPDIR:-/tmp}/$NAME-$PORT
USER_=kunaitest PASS=kunaitestsecret
case "${1:-start}" in
  start)
    if [ -n "${KUNAI_MINIO_BIN:-}" ]; then
      "$0" stop
      mkdir -p "$DIR/data"
      MINIO_UPDATE=off MINIO_ROOT_USER=$USER_ MINIO_ROOT_PASSWORD=$PASS MINIO_DOMAIN=localhost \
        nohup "$KUNAI_MINIO_BIN" server --address "127.0.0.1:$PORT" "$DIR/data" >"$DIR/log" 2>&1 &
      echo $! >"$DIR/pid"
    else
    docker rm -fv "$NAME" >/dev/null 2>&1 || true
    docker run -d --name "$NAME" -p "127.0.0.1:$PORT:9000" -e MINIO_ROOT_USER=$USER_ -e MINIO_ROOT_PASSWORD=$PASS -e MINIO_DOMAIN=localhost \
      -v /data "$IMAGE" server /data >/dev/null
    fi
    for _ in $(seq 1 60); do
      if curl -sf "http://127.0.0.1:$PORT/minio/health/live" >/dev/null; then echo "minio: http://127.0.0.1:$PORT"; exit 0; fi
      sleep 0.5
    done
    { [ -n "${KUNAI_MINIO_BIN:-}" ] && cat "$DIR/log" || docker logs "$NAME"; } | tail -20
    echo "minio did not start" >&2
    exit 1
    ;;
  env)
    echo "export KUNAI_TEST_S3=http://127.0.0.1:$PORT AWS_ACCESS_KEY_ID=$USER_ AWS_SECRET_ACCESS_KEY=$PASS AWS_REGION=us-east-1"
    ;;
  stop)
    if [ -f "$DIR/pid" ]; then kill "$(cat "$DIR/pid")" 2>/dev/null || true; rm -rf "$DIR"; fi
    docker rm -fv "$NAME" >/dev/null 2>&1 || true
    ;;
  *) echo "usage: $0 start|stop|env" >&2; exit 2 ;;
esac
