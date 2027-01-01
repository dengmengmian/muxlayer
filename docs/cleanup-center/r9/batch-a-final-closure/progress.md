# Batch A Final Closure — Progress Ledger

- Branch: `cleanup-engine-r9`
- Initial HEAD: `7675cd9` (tree `c1d5fa2`)
- Current code candidate: `6b41943` + test harness `a8598cb`
- Reference main (not modified this round): `1e781e3`
- Started: 2027-01-01
- Last updated: 2027-01-02

## Current Phase

Phase 15: implementation/validation/evidence complete with honest PARTIAL
limits; final local commit and workspace verification.

## Completed Tasks

- Confirmed baseline repository/branch state.
- Located root cause of 39.98s internal-disk second scan: full fallback due to
  `ChangeSet.truncated=true` from `delete_subtree`, plus pending-change merge
  dropping subtree invalidation facts.
- Implemented subtree invalidation facts and scoped predicates for
  Large/Dupes/Smart/Developer; fixed bounded `ChangeSet::merge_bounded` shared
  by coordinator and pending-change merge; fixed unchanged-file ChangeSet noise.
- Added runtime deep corruption quarantine/recovery (`INDEX_RECOVERED`) with
  real corruption regression.
- Hardened nested plan/keep-copy overlap handling; added P01–P20 real isolated
  physical release matrix (17 observations, APFS clone cases covered).
- Added cross-module candidate accounting model with same-file merge,
  parent/child dedup, hardlink/clone/physical selection accounting, protection
  and duplicate-keep conservatism.
- Bound Spotlight `mdls` cache reuse to bundle identity/version/stat evidence.
- Extended benchmark harness with run metadata/run_id, RSS before/peak/after
  stages, controlled small-change benchmark, and phased 1M/5M crash matrix
  support (`--crash-phase`).
- Full regressions executed (all green):
  - muxlayer-cleanup: all test binaries passed (32 binaries, 0 failed).
  - muxlayer-index: all test binaries passed (8 binaries, 0 failed).
  - Tauri lib: 2250 passed, 0 failed, 5 ignored.
  - Tauri cleanup integration: unified 7, a11 final 4, a12 incremental 3,
    r7 8, fault injection 10 — all passed.
  - Frontend: tsc PASS, vitest 82 files/1144 PASS, vite build PASS.

## Active Agents

- None (sequential execution; multi-agent optional infrastructure was not
  available as a reliable shared-worktree scheduler in this session).

## Remaining Tasks

- None executable without user/environment change: Desktop D01–D40 requires an
  unlocked/visible display session; Windows native/index compile requires MSVC
  SDK + Windows runtime; 30-min real watcher soak not run.
- Final docs/evidence local commit and final workspace verification performed
  at handoff.

## Open Defects (honest final state)

- True object-level project/rule/group/file incremental recomputation is only
  module-level selective reuse plus bounded change facts.
- First-scan streaming provisional business results before index commit not
  implemented; first_result_ms 45.16s HOME / 75.82s internal disk.
- Global candidate model exists in core with 8 unit tests (after review fixes);
  production UI/commands still not wired to it.
- Memory reduction not completed; stage RSS measurement added only.
- 5M crash matrix covers write 1/25/50/90% + full staging pre-publish on 1M/5M;
  secondary-index/accounting/publish-after/reclaim/WAL phases not executed.
- Desktop bundle built and launched; visible window/AX blocked by display shield.
- Windows cleanup cross-check PASS; index/Tauri blocked by MSVC/offline crate/native absent.
- Independent review 2 P1 + 6 P2 all fixed; full tests rerun PASS.

## Blocked Items (pending verification)

- Windows native runtime / MSVC SDK.
- macOS AX permissions for Desktop automation (to verify).

## Last Verified Commands (final candidate 053f299)

- `cargo test -p muxlayer-cleanup --offline --no-fail-fast` → 33 binaries / 244 passed
- `cargo test -p muxlayer-index --offline --no-fail-fast` → 8 binaries / 65 passed
- `cargo test --manifest-path src-tauri/Cargo.toml --lib --offline` → 2250 passed, 5 ignored
- Tauri cleanup integration suites → unified 7, a11 4, a12 4, r7 8, fault 10; stability 1 PASS
- `./node_modules/.bin/tsc --noEmit` → PASS
- `./node_modules/.bin/vitest run` → 82 files / 1144 passed
- `./node_modules/.bin/vite build` → PASS
- 1M/5M phased crash matrices → 5 phases each, exit 99, old generation preserved
- 5M index benchmark → 1,538,428,928 bytes; write 40.60s + finish 29.75s
- macOS isolated Desktop build → PASS; process launched; GUI blocked by display shield
- Windows cross checks → cleanup PASS; index BLOCKED stdlib.h; Tauri BLOCKED offline vswhom

## Next Executable Action

Collect release benchmark logs, run 5M crash matrix, then attempt isolated
Desktop build/acceptance and Windows cross-check; generate final evidence/docs.
