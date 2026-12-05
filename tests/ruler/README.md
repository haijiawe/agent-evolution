# Frozen ruler corpus

Each case is a directory with `sessions/` and one golden per ruler version. The
goldens are the ruling, not a snapshot to regenerate until the code agrees:

- `h1` separates v1 (counts every long turn) from v2 (counts user turns only).
- `frictions` exercises the tool-error, repeat, refusal, compaction, and runtime
  thresholds with the same output under both versions.

If a counting rule changes, add a new ruler version and a new golden directory.
Never edit an old golden to make a changed ruler pass; that is the drift this
corpus exists to catch.
