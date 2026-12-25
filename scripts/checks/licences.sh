#!/usr/bin/env bash
# Open-source licences in Settings has every crate that's in Cargo.lock.
set -euo pipefail
cd "$(dirname "$0")/../.."
build-aux/licences.py --check
