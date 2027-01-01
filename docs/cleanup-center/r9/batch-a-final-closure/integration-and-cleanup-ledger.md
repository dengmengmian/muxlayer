# Integration and Cleanup Ledger — Batch A Final Closure

## Git

- Branch: `cleanup-engine-r9`
- Initial HEAD: `7675cd95b8c97cb0ab40f11bf6480439c9021076` (tree `c1d5fa2720ab4ac730e38af407480b1e91e28372`)
- Production code candidate: `053f2994ac509da8a749d0a8afb25dccf243ff55` (tree `e4151e723019625940808c695d46aba78cb5873c`)
- Local main unchanged: `1e781e3e684980b2115697852071a1e800f34b7b`
- `origin/main`: unchanged from previous authorized round (`1e781e3...`); this round performed no push/tag/release.
- Main not merged this round; no new branch/worktree created.
- Commits this round:
  - `6b41943` perf(cleanup): localize incremental invalidation and harden recovery/accounting
  - `a8598cb` test(cleanup): record run identities, memory stages and phased crash matrix
  - `7d396ba` fix(cleanup): avoid ancestor directory metadata invalidating Developer; add stability fixture
  - `053f299` fix(cleanup): resolve final review findings
  - (final local docs/evidence commit appended after this file; see `git log`)

## Temporary resources cleaned

Task-owned paths removed and verified absent:
- `/private/tmp/muxlayer-r9-a-final-index-matrix*`, `/private/tmp/muxlayer-r9-a-final-desktop-lab`, `/private/tmp/muxlayer-r9-a-final-desktop-evidence`
- `/private/tmp/r9-final-bench`, `/private/tmp/r9-final-diag`
- task raw logs/results `/private/tmp/r9_final_*`, `/private/tmp/r9_index_*`, `/private/tmp/r9_p_matrix*`, `/private/tmp/r9_win_*`, `/private/tmp/r9_desktop_*`, `/private/tmp/r9_make_r8_lab.log`, `/private/tmp/r9_closure_prompt.md`, `/private/tmp/r9_batch_a_final_prompt.txt`
- isolated test-ID host artifacts `~/Library/WebKit/com.mengmian.agentgate.cleanup-r8-acceptance` and `~/Library/Caches/com.mengmian.agentgate.cleanup-r8-acceptance`
- lab-owned app process stopped (PID 30452); no MuxLayer/test benchmark processes left.

Retained:
- `cleanup-engine-r9` with all valid local commits.
- Test code and acceptance scripts (`scripts/cleanup-acceptance`, `scripts/cleanup-engine-audit`).
- Desensitized evidence under `docs/cleanup-center/r9/batch-a-final-closure/evidence/`.
- Pre-existing/unowned temp paths from other sessions were NOT deleted.

## Data safety

- Real HOME / developer directory / internal disk scans read-only; no real user file writes/deletes/quarantine/uninstall.
- All destructive experiments (P01–P20, crash children, corruption overwrite, fixture cleaning) only inside task-created `/private/tmp/muxlayer-r9-a-final-*` or temp fixture directories; user setting "do not trigger cloud downloads" respected.
- Production `/Applications/MuxLayer.app` untouched; isolated debug bundle only.
- No system permission changes or toolchain installs.
