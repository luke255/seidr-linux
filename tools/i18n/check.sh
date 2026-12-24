#!/usr/bin/env bash
# Fail on a missing, stale or malformed translation. Needs python3 and msgfmt; no build.
set -euo pipefail
cd "$(dirname "$0")"
python3 i18n.py check
python3 selftest.py
