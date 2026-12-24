# Handover, 24 December 2026

For whoever takes this over. Delete it once read.

**What Luke wants:** Seiðr on GNOME, doing what Android does, nothing dropped without his say-so. He's concerned the last agent
overcomplicated things and used too many tokens. When unsure, do what Android does and no more, and don't invent questions or safeguards.

**Where it is:** 225 of 1,638 rows built, 61 of them independently checked (`docs/parity/status.tsv`). On `main`, checks passing: the
window and colours, the server client, signing in, sync rules, and the rules for Connect, sharing and Cast. No downloads yet.
- `job/a3` (worktree `~/.cache/seidr-linux/worktrees/a3`): the player. Not merged.
- `job/a5` (worktree `.../a5`): Home, Library, Search and pages. Just started, not merged.

**Next, for something he can use:** finish and merge both, then the queue, then Now Playing (A6). `docs/PLAN.md` has the rest.
Not independently checked: signing in, the fixes to the server client, the window and colours, the Connect rules.

**Worth questioning:** the process here (`docs/BRIEF.md`: a row per behaviour, separate checkers) is heavy. Keep the list, so nothing
is lost; the rest can be lighter.

**Rules that stand:** no remote, push or release until Luke says so. `../seidr` is read-only for this project. Never his real server or real
desktop session in tests. Builds go through `tools/sdk.sh`, which limits them: his laptop ran out of memory once.

**Promised to him:** show him the narrow player bar with music in it, and, at the very end, send Android's agent
`docs/parity/audit/android-bugs.md` (the first two bugs are fixed there already).
