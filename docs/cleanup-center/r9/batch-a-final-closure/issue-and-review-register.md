# Batch A Final Closure — Issue and Review Register

Status values: `FIXED` (code + regression verified), `PARTIAL`, `OPEN`,
`BLOCKED`, `NOT_EXECUTED`.

| ID | Pri | Summary | Status | Evidence / Remaining |
|---|---|---|---|---|
| R9-010 | P1 | Physical release experiments not fully proven | PARTIAL | Added real isolated P01–P20 matrix `r9_physical_release_matrix_test` (17 emitted observations covering P01–P16, P18–P20, P17 via plan overlap tests); APFS clone cases real. |
| R9-013 | P1 | Global cross-module candidate physical merge | PARTIAL | Core `candidates.rs` model + 7 tests implement same-path merge, physical object/clone group dedup, parent/child overlap, protection/keep constraints, dynamic selection accounting. Not yet wired into production UI/IPC plan flow. |
| R9-025 | P1 | Business accounting semantics not unified | PARTIAL | `candidates.rs` exposes eligible/recommended/selected/estimated_reclaimable/shared/unknown/protected + confidence; existing accounting summary retained. Adapter from all live module views to candidate set not wired. |
| R9-049 | P2/P1 | First-scan intermediate business results | OPEN | No production streaming provisional results before index commit; `first_result_ms` still measured after index publication. |
| R9-050 | P1 | Runtime deep index corruption recovery | FIXED | `recover_corrupt_index` single-flight quarantine + rebuild; review-hardened under index_db lock with truthful failure reporting; schema errors no longer quarantined; test passed. |
| R9-063 | P1 | 5M crash matrix incomplete | PARTIAL | `index_bench --crash-phase` executed write 1/25/50/90% + full staging pre-publish on 1M & 5M (old generation preserved, exit 99); remaining 5 phase points not separately executed. |
| R9-066 | P1 | Desktop acceptance not real | BLOCKED | Isolated debug Tauri app built (hash 01d3dca…) and process launched (PID 30452); display shield hides window/AX, D01–D40 interactions not executable (see `desktop-acceptance.md`). |
| R9-091 | P1 | Module-internal local update | PARTIAL | Bounded `ChangeSet` drives module-level selective reuse and scope predicates; large/dupes still recompute selected module from shared snapshot. |
| R9-092 | P1 | Internal disk/Dev subprocess count over target | PARTIAL | Internal disk first 137 (<200) fixed; Dev directory final run 216 (>150 target; earlier 110) not stable across environment; no best-value splicing. |
| R9-096 | P1 | Memory governance | PARTIAL | Harness now records RSS before/peak/after and delta; snapshot peak retention not eliminated. |
| R9-097 | P1 | Developer single-project recompute | PARTIAL | Scope predicates skip Developer for unrelated changes; when affected, Developer still scans all projects. |
| R9-098 | P1 | Smart rule-level incremental | PARTIAL | Module skip/reuse and scope path predicates; when affected, all smart rules re-evaluate. |
| R9-099 | P1 | Disk whole re-derive | PARTIAL/FAIL | Disk tree still derived from full index each scan; incremental subtree patch not implemented. |
| R9-100 | P1 | Large/Dupes per-file/group incremental | PARTIAL | Large/Dupes selectively skipped or fully re-derived from shared snapshot; no per-file/group hash cache. |
| R9-101 | P1 | Internal disk second scan 39.98s root cause | FIXED (root cause) | `ChangeSet.truncated` forced by `delete_subtree` + invalidated-subtree blanket invalidation + merge dropping subtree facts. Fixed and unit/integration tested; release re-measure pending. |
| R9-102 | P1 | First result waits index commit | OPEN | Streaming provisional publisher not implemented. |
| R9-103 | P1 | Old/new Disk/Dev/shared snapshots resident | PARTIAL | Stage metric added; dual-resident peak remains by design until streaming/shared subtree implementation. |
| R9-104 | P1 | Memory metric ambiguity | FIXED (measurement) | `rss_before_kib`, `peak_rss_kib`, `rss_after_kib`, `rss_delta_peak_kib` in benchmark runs. |
| R9-105 | P1 | Global cross-module physical selection model | PARTIAL | Core model implemented and tested; production integration pending. |
| R9-106 | P1 | Real unclassified/reverse coverage missing | PARTIAL | Real coverage counts/partial reasons exist; Top100/unclassified/independent reference NOT_EXECUTED (see `coverage-summary.json`, `top100-summary.json`). |
| R9-107 | P1 | Desktop acceptance infrastructure missing | PASS (infra) | Isolated bundle build + lab fixture + script ran; app built/launched; window visibility blocked by environment. |
| R9-108 | P1 | 5M crash matrix phases | PARTIAL | 1M/5M independent checkpoint copies, 5 phases (write1/25/50/90 + staging_complete) passed with exit99, old generation preserved, first summary ≤0.03ms; 5 phases not executed. |
| R9-109 | P1 | Mixed benchmark run identities | FIXED | Harness emits metadata with `run_id`, commit/tree, binary hash, platform, dataset/scope; raw outputs preserved per run. |
| R9-110 | P1 | Windows evidence inconsistent | PARTIAL | cleanup cross-check PASS; index blocked stdlib.h; Tauri Windows check blocked offline vswhom; native runtime BLOCKED; exact errors recorded 2027-01-02. |
| R9-111 | P1 | Config revision read outside publication lock race | PARTIAL | Code reads revisions before lock and validates generation inside lock; existing configuration regression passes; no dedicated concurrent stress proof added. |
| R9-112 | P2 | Git static HEAD/ref parser boundaries | PASS (existing regressions) | Existing worktree tests cover detached HEAD, packed-refs, worktree `.git` file, special paths; no new parser bypass introduced. |
| R9-113 | P2 | Spotlight `mdls` TTL stale app metadata | FIXED | `app_bundle_evidence` binds path/bundle/version/build + root/Contents/Info.plist/MacOS/PlugIns/Frameworks child metadata; unit test covers nested binary replacement. |
| R9-114 | P1 | Incremental parity fields incomplete | FIXED (fixture scope) | Expanded a12 parity to full Large fields, Dupes groups/copies, Dev asset fields, Smart items + summaries. |
| R9-115 | P1 | Matrices incomplete | PARTIAL | I/P/D/gates documented honestly from actual executions; I01–I60 not every scenario has isolated dedicated test. |


## Independent Review Findings (2027-01-02)

独立只读审查范围：`git diff 7675cd9..HEAD -- crates/muxlayer-index/src crates/muxlayer-cleanup/src src-tauri/src/cleanup`。

| ID | Sev | Finding | Fix | Regression |
|---|---|---|---|---|
| REV-01 | P1 | `recover_corrupt_index` released publication lock then quarantined/reopened outside a writer lock; concurrent watcher could recreate DB and have it moved; holding publication while waiting index lock could block publication. | Recovery now acquires `index_db` lock for the whole quarantine/reopen, updates publication state in a short critical section, installs fresh connection under lock; no publication lock wait on long index ops. | `cleanup_r9_unified_test` corruption + full suite PASS |
| REV-02 | P1 | Developer removed/renamed ancestor directory (e.g. `~/code` → `~/code2`) was dead-code skipped, reusing stale project roots. | Removed dead branch; removed/renamed dir overlapping dev root returns affected; updated ancestor metadata still does not. | `ancestor_directory_update_does_not_invalidate_developer_scope` (added removal assertion) PASS |
| REV-03 | P2 | `recover_corrupt_index` result discarded in sync/coordinator; recovery failure could report `INDEX_RECOVERED` and bump recovery_count. | Result propagated; success-only counters; failure adds `index_recovery` failure; coordinator records recovery error. | unified/fault suites PASS |
| REV-04 | P2 | `is_corruption_text` treated `no such table/column` (migratable old schema) as corruption, risking destructive quarantine. | Only SQLite corruption/notadb/encrypted text remains; schema errors excluded. | `schema_migration_errors_are_not_destructive_corruption` PASS |
| REV-05 | P2 | Candidate `eligible/recommended` included keep-containing parent/keep itself; `eligible=false` candidate could still be selected. | Eligible/recommended/selection share `blocked_reason` with keep checks; ineligible blocked first after protection priority. | candidates 8 tests PASS |
| REV-06 | P2 | Merged same-path candidate ids lost secondary module ids; selecting by alias silently returned 0. | `GlobalCandidateSet` keeps alias→primary map; selection accepts any module source id. | `merged_module_aliases_select_the_same_candidate_and_ineligible_is_not_selected` PASS |
| REV-07 | P2 | `candidates` doc claimed single authority while not wired to production plan pipeline. | Module doc now explicitly states core model not yet wired; accurate status kept PARTIAL. | docs/evidence updated |
| REV-08 | P2 | Spotlight cache evidence missed nested bundle binary/plugin replacement. | Added `MacOS`/`PlugIns`/`Frameworks` metadata + direct child stat evidence; test replaces nested binary. | `spotlight_cache_evidence_invalidates_on_upgrade_and_replacement` PASS |

所有确认的 P1 与可修复 P2 已修复并运行相应回归；未发现遗留 P0。
