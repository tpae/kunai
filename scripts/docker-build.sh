#!/usr/bin/env bash
# Build the kunai image (tag kunai:local, as deploy/compose.yaml expects, or
# KUNAI_IMAGE, which it reads too).
# Behind a TLS-intercepting proxy, set KUNAI_BUILD_CA to its CA bundle; the
# build then uses the host network and HTTPS_PROXY.
set -euo pipefail
cd "$(dirname "$0")/.."
args=(-t "${KUNAI_IMAGE:-kunai:local}")
if [ -n "${KUNAI_BUILD_CA:-}" ]; then
  args+=(--network host --secret "id=extra_ca,src=$KUNAI_BUILD_CA"
    --build-arg "HTTPS_PROXY=${HTTPS_PROXY:-}" --build-arg "NO_PROXY=${NO_PROXY:-}")
fi
DOCKER_BUILDKIT=1 docker build "${args[@]}" .
