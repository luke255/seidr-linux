#!/usr/bin/env bash
# core, engine and visualiser must stay free of GTK, however indirectly: that's what lets them be tested without a window.
set -euo pipefail
cd "$(dirname "$0")/.."
bad=0
for crate in seidr-core seidr-engine seidr-visualiser; do
    # Its own line first, so an empty or failed listing can't pass.
    tree=$(cargo tree --locked --package "$crate" --edges all --target all --all-features --prefix none)
    grep -q "^$crate " <<<"$tree" || { echo "check-deps: can't list what $crate uses" >&2; exit 1; }
    if found=$(grep -E '^(gtk|gdk|gsk|libadwaita)[0-9]*(-sys|-macros)? ' <<<"$tree" | sort -u); then
        echo "check-deps: $crate must not use GTK or libadwaita, but it brings in:" >&2
        echo "$found" >&2
        bad=1
    fi
done
exit $bad
