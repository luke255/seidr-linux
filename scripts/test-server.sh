#!/usr/bin/env bash
# The engine against a real, throwaway Navidrome (docs/TESTING.md): starts one, runs the tests, wipes it.
#   scripts/test-server.sh [name of a test]
set -euo pipefail
cd "$(dirname "$0")/.."
name=engine-$$
trap 'tests/server/nd.py "$name" stop' EXIT
tests/server/nd.py "$name" start >/dev/null
SDK_ARGS="--env=SEIDR_TEST_ND=$HOME/.cache/seidr-linux/test-server/$name" \
    tools/sdk.sh cargo test --locked --package seidr-engine --test navidrome -- "$@"
