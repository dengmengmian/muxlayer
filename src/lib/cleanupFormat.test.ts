import { formatAssetKindLabel } from "@/types/cleanup";
import { describe, expect, it } from "vitest";
import { cleanup } from "@/lib/i18n/messages/cleanup";
import {
  CLEANUP_ERROR_CODES,
  CLEANUP_REASON_CODES,
  formatBytes,
  historyDisplayStatus,
  historyItemBreakdown,
  historyStatusKey,
  historyStatusTone,
  localizeBackendText,
  outcomeLabelKey,
  refreshScopeLabel,
  rowStatusLabelKey,
} from "./cleanupFormat";

describe("cleanup formatting", () => {
  it("formats bytes with binary units and honest zero", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1024)).toBe("1.00 KB");
    expect(formatBytes(5 * 1024 ** 3)).toBe("5.00 GB");
    expect(formatBytes(-5)).toBe("0 B");
  });

  it("normalizes DB status strings to translation keys", () => {
    expect(historyStatusKey("Completed")).toBe("cleanup.status.completed");
    expect(historyStatusKey("PartiallyCompleted")).toBe(
      "cleanup.status.partially_completed"
    );
    expect(historyStatusKey("RecoveryRequired")).toBe(
      "cleanup.status.recovery_required"
    );
    expect(historyStatusKey("skipped")).toBe("cleanup.status.failed");
    expect(historyStatusTone("Completed")).toBe("live");
    expect(historyStatusTone("Failed")).toBe("bad");
  });

  it("normalizes backend outcome status casing", () => {
    expect(outcomeLabelKey("Interrupted")).toBe("cleanup.outcome.interrupted");
    expect(outcomeLabelKey("partially_completed")).toBe(
      "cleanup.outcome.partially_completed"
    );
  });

  it("shows skipped-only history as skipped instead of partially completed", () => {
    expect(historyDisplayStatus("PartiallyCompleted", 0, 2).key).toBe(
      "cleanup.status.skipped"
    );
    expect(historyDisplayStatus("PartiallyCompleted", 0, 1, 1).key).toBe(
      "cleanup.status.partially_completed"
    );
    expect(historyDisplayStatus("PartiallyCompleted", 1, 1).key).toBe(
      "cleanup.status.partially_completed"
    );
  });

  it("localizes known backend reasons for English only", () => {
    expect(localizeBackendText("未提交修改 1 处", "en")).toBe(
      "1 uncommitted change"
    );
    expect(localizeBackendText("未提交修改 2 处", "en")).toBe(
      "2 uncommitted changes"
    );
    expect(localizeBackendText("含受保护本地文件（1）：.env", "en")).toBe(
      "1 protected local file: .env"
    );
    expect(localizeBackendText("未提交修改 1 处", "zh")).toBe(
      "未提交修改 1 处"
    );
    expect(localizeBackendText("命中保护规则：用户保护目录", "en")).toBe(
      "Matches protection rule: user-protected directory"
    );
    expect(localizeBackendText("unknown text", "en")).toBe("unknown text");
  });

  it("localizes R7 Smart/Apps/Scope templates without mixed-language output", () => {
    expect(
      localizeBackendText("Google Chrome 正在运行，缓存已阻止清理", "en")
    ).toBe("Google Chrome is running; cache cleanup blocked");
    expect(
      localizeBackendText(
        "Google Chrome · 仅磁盘/代码缓存，浏览器配置与用户数据不在此范围",
        "en"
      )
    ).toBe(
      "Google Chrome · disk/code cache only; browser profiles and user data are out of scope"
    );
    expect(localizeBackendText("早于保留期的历史日志", "en")).toBe(
      "Logs older than the retention window"
    );
    expect(
      localizeBackendText("系统级应用数据（需要管理员权限，跳过）", "en")
    ).toBe("System-level app data (needs admin rights; skipped)");
    expect(
      localizeBackendText("部分目录无权限访问，刷新已中止并保留原有快照", "en")
    ).toBe(
      "Some folders are unreadable; refresh aborted and the previous snapshot was kept"
    );
    expect(
      localizeBackendText(
        "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描",
        "en"
      )
    ).toBe(
      "Scan results expired (another module changed files or protection rules); rescan"
    );
    expect(localizeBackendText("检测到 foo，保留整个缓存目录", "en")).toBe(
      "Detected foo; entire cache directory kept"
    );
    expect(
      localizeBackendText(
        "文件已移入隔离区，但隔离记录状态写入失败，待对账确认：x",
        "en"
      )
    ).toBe(
      "File moved to quarantine, but the quarantine record could not be updated (reconcile after restart): x"
    );
    // Unknown mixed sentence must not be partially substituted.
    const mixed = "文件已恢复到原路径，但未知错误：x";
    expect(localizeBackendText(mixed, "en")).toBe(mixed);
    expect(localizeBackendText("检测到 foo，保留整个缓存目录", "zh")).toBe(
      "检测到 foo，保留整个缓存目录"
    );
  });

  it("localizes R2.2 build-unit cleanup reasons and kind labels", () => {
    expect(
      localizeBackendText(
        "已验证 5781 个 Cargo 构建单元（41048 个文件，232.79 GiB，可按单元清理；未归属内容保持不动）",
        "en"
      )
    ).toBe(
      "Verified 5781 Cargo build units (41048 files, 232.79 GiB; cleaned per unit, unattributed content kept)"
    );
    expect(
      localizeBackendText(
        "deps 中保留未归属内容 17 个（246.3 MiB）：未归属文件、哈希未匹配 .fingerprint",
        "en"
      )
    ).toBe(
      "deps keeps 17 unattributed items (246.3 MiB): Unattributed files、Hash not in .fingerprint"
    );
    expect(
      localizeBackendText(
        "保留未通过对象内部标识校验的增量对象 1536 个（1.98 GiB）",
        "en"
      )
    ).toBe(
      "Kept 1536 incremental objects that failed internal provenance validation (1.98 GiB)"
    );
    expect(
      localizeBackendText(
        "无法整体清理：deps 结构无法确认：deps 中出现无法归属的文件 cua_driver_sdk.d",
        "en"
      )
    ).toContain("Whole-profile cleanup blocked: deps layout unconfirmed:");
    expect(
      localizeBackendText("deps 中保留未归属内容 1 个（4 KiB）", "zh")
    ).toBe("deps 中保留未归属内容 1 个（4 KiB）");
    expect(formatAssetKindLabel("rust_build_artifacts")).toBe(
      "Rust verified build units"
    );
  });

  it("separates partial and cancelled history items from completed and skipped", () => {
    expect(
      historyItemBreakdown(
        { itemsCompleted: 2, itemsSkipped: 1, itemsFailed: 0 },
        [
          { status: "completed" },
          { status: "partially_completed" },
          { status: "cancelled" },
        ]
      )
    ).toEqual({
      completed: 1,
      partial: 1,
      cancelled: 1,
      skipped: 0,
      failed: 0,
      interrupted: 0,
    });
    expect(
      historyItemBreakdown(
        { itemsCompleted: 0, itemsSkipped: 2, itemsFailed: 0 },
        [{ status: "skipped" }, { status: "blocked" }]
      )
    ).toEqual({
      completed: 0,
      partial: 0,
      cancelled: 0,
      skipped: 2,
      failed: 0,
      interrupted: 0,
    });
    expect(
      historyItemBreakdown(
        { itemsCompleted: 1, itemsSkipped: 0, itemsFailed: 1 },
        [{ status: "completed" }, { status: "interrupted" }]
      )
    ).toEqual({
      completed: 1,
      partial: 0,
      cancelled: 0,
      skipped: 0,
      failed: 0,
      interrupted: 1,
    });
  });

  it("maps rust row statuses to translation keys", () => {
    expect(rowStatusLabelKey("cleanable")).toBe(
      "cleanup.rust.status.cleanable"
    );
    expect(rowStatusLabelKey("weird")).toBe("cleanup.rust.status.unknown");
  });

  it("localizes shared-build-directory drift and npm/xcode notes (F11)", () => {
    expect(
      localizeBackendText("共享构建目录（被多个项目共用），默认保护", "en")
    ).toBe(
      "Shared build directory (used by multiple projects) — protected by default"
    );
    expect(
      localizeBackendText("本版本不使用强制全量清理；离线安装会受影响", "en")
    ).toContain("offline installs may be affected");
    expect(localizeBackendText("重新编译生成，但可能耗时较长", "en")).toContain(
      "Regenerated by rebuilding"
    );
    expect(formatAssetKindLabel("rust_build_artifacts", "zh")).toBe(
      "Rust 已验证构建单元"
    );
  });

  it("localizes refresh scopes instead of leaking backend tokens (F12/F13)", () => {
    expect(refreshScopeLabel("project:Demo App", "en")).toBe(
      "Project: Demo App"
    );
    expect(refreshScopeLabel("project:Demo App", "zh")).toBe("项目：Demo App");
    expect(refreshScopeLabel("repository", "en")).toBe("Repository");
    expect(refreshScopeLabel("root", "zh")).toBe("开发目录");
    expect(refreshScopeLabel("global-caches", "en")).toBe("Global caches");
    expect(refreshScopeLabel(null, "en")).toBe("—");
  });

  it("has cleanup i18n mappings for every backend reason and error code (F08)", () => {
    for (const code of CLEANUP_REASON_CODES) {
      const entry = cleanup[`cleanup.reason.${code}`];
      expect(entry, `missing cleanup.reason.${code}`).toBeTruthy();
      expect(entry[0].length).toBeGreaterThan(0);
      expect(entry[1].length).toBeGreaterThan(0);
    }
    for (const code of CLEANUP_ERROR_CODES) {
      const entry = cleanup[`cleanup.error.${code}`];
      expect(entry, `missing cleanup.error.${code}`).toBeTruthy();
      expect(entry[0].length).toBeGreaterThan(0);
      expect(entry[1].length).toBeGreaterThan(0);
    }
    for (const code of [
      "IGNORED_PROTECTED",
      "IGNORED_UNKNOWN",
      "INTERNAL",
      "UNSUPPORTED_PLATFORM",
      "PRUNE_REQUIRES_REPO_SELECTION",
    ]) {
      expect(cleanup[`cleanup.reason.${code}`]).toBeTruthy();
    }
    for (const code of ["INTERNAL_ERROR", "DATABASE_ERROR"]) {
      expect(cleanup[`cleanup.error.${code}`]).toBeTruthy();
    }
  });

  it("localizes new R2.1 backend reasons in English", () => {
    expect(
      localizeBackendText(
        "存在受保护的 Git ignored 内容（.env、密钥或个人文件）；永久阻止移除，不会自动备份或移动",
        "en"
      )
    ).toContain("Protected Git ignored content");
    expect(
      localizeBackendText(
        "含无法确认是否可再生的 ignored 内容（2）：a, b",
        "en"
      )
    ).toBe("2 unverified ignored entries: a, b");
    expect(
      localizeBackendText(
        "Cargo 版本可用性：项目固定工具链 1.96.0 未列入已验证清理能力，仅只读分析",
        "en"
      )
    ).toContain("Pinned toolchain 1.96.0");
    // Chinese locale keeps the original backend text.
    expect(localizeBackendText("无法确认是否可再生，按保护处理", "zh")).toBe(
      "无法确认是否可再生，按保护处理"
    );
  });
});
