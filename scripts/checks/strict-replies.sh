#!/usr/bin/env bash
# Sync deletes files on the strength of a StrictReply, so only the strict client's Fresh may be one (and the tests' Pretend).
set -euo pipefail
cd "$(dirname "$0")/../.."
found=$(grep -rnE '^\s*(unsafe )?impl.*StrictReply\s+for' crates --include='*.rs' | sed -E 's/:[0-9]+:/: /' | sort)
want='crates/core/src/sync/testing.rs: impl<T> StrictReply for Pretend<T> {
crates/engine/src/sync_server.rs: impl<T> StrictReply for Fresh<T> {'
[[ $found == "$want" ]] || { printf 'strict-replies: only Fresh may be a StrictReply. Found:\n%s\n' "$found" >&2; exit 1; }
# And the made-up servers and stores are never in the app.
if grep -nE 'seidr-core.*testing' crates/*/Cargo.toml | grep -v 'crates/engine/Cargo.toml'; then
    echo "strict-replies: only engine's tests may have core's testing feature" >&2; exit 1
fi
