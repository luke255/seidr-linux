#!/usr/bin/env bash
# The gallery (docs/UI.md) builds, and every shared piece is in it: unused ones are only noticed with the feature on.
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo clippy --quiet --locked --package seidr --features gallery --all-targets -- -D warnings
