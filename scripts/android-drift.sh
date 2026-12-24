#!/bin/sh
# What has changed in the Android app since the list was made. Reads ../seidr, never writes to it.
cd "$(dirname "$0")/.." && git -C ../seidr diff --stat "$(cat docs/parity/android-commit)" -- app/src docs CHANGELOG.md
