/* MuxLayer Cleanup Center R0.1 原型示意数据（全部虚构，不读取真实磁盘）
 * 数据工厂：所有汇总值由分项推导，保证同一流程内数学一致。
 */
(function () {
  "use strict";
  const MB = 1024 * 1024;
  const GB = 1024 * MB;
  const mb = (n) => Math.round(n * MB);

  // ───────────────────────── 开发项目 ─────────────────────────
  function defaultProjects() {
    const P = [
      ["muxlayer-core", "~/Develop/apps/muxlayer-core", "Rust", "muxlayer-core", "main", false, 48, 2386, 160, 1240, 713, "Rust 增量缓存", 0, "active", false, "", "default", "mux-layer-core"],
      ["codeleveler", "~/Develop/codeleveler", "Rust", "codeleveler", "main", false, 96, 4936, 205, 1536, 1920, "Rust 增量缓存", 0, "building", false, "", "workspace", "CodeLeveler"],
      ["agentgate-proxy", "~/work/agentgate-proxy", "Rust", "agentgate-proxy", "main", false, 32, 1475, 82, 61, 620, "Rust 增量缓存", 6, "idle", false, "", "default", "AgentGate"],
      ["meshvia-node", "~/work/meshvia-node", "Rust", "meshvia-node", "feat/custom-target", false, 18, 1126, 51, 225, 410, "Rust 增量缓存", 3, "idle", false, "", "custom-target", "MeshVia"],
      ["builddir-demo", "~/Develop/builddir-demo", "Rust", "builddir-demo", "main", false, 22, 758, 113, 184, 330, "Rust 增量缓存", 3, "idle", false, "", "custom-builddir", "builddir-demo"],
      ["tiny-cli", "~/Develop/tiny-cli", "Rust", "tiny-cli", "main", false, 6, 328, 41, 20, 110, "Rust 增量缓存", 9, "idle", false, "", "default", "tiny-cli"],
      ["shared-target-lab", "~/Develop/shared-target-lab", "Rust", "shared-target-lab", "main", false, 14, 1638, 102, 205, 0, "Rust 增量缓存（受保护）", 12, "protected", true, "共享构建目录：3 个项目共用同一 target，默认保护", "shared-target", "shared-target-lab"],
      ["unknown-state-demo", "~/work/unknown-state-demo", "Rust", "unknown-state-demo", "develop", false, 9, 635, 40, 30, 500, "Rust 增量缓存", 2, "unknown", false, "构建状态无法确认（未找到可判定的构建锁）", "default", "unknown-state-demo"],
      ["client-secret-project", "~/work/client-secret-project", "Rust", "client-secret-project", "main", false, 26, 1229, 88, 140, 450, "Rust 增量缓存", 15, "protected", true, "用户保护项目（设置中已保护）", "default", "client-secret-project"],
      ["notes-sync", "~/work/notes-sync", "Node", "notes-sync", "main", false, 62, 348, 1884, 512, 1884, "node_modules（需重新安装）", 1, "active", false, "", "default", "notes-sync"],
      ["pixel-chart", "~/Develop/pixel-chart", "Python", "pixel-chart", "main", false, 8, 399, 422, 123, 399, "__pycache__ 与测试缓存", 21, "idle", false, "", "default", "pixel-chart"],
      ["swift-notes", "~/Develop/swift-notes", "Swift", "swift-notes", "main", false, 21, 1270, 48, 614, 1240, ".build 构建产物", 14, "idle", false, "", "default", "swift-notes"],
      ["legacy-admin", "~/work/legacy-admin", "Node", "legacy-admin", "main", false, 30, 0, 625, 205, 625, "node_modules（需重新安装）", 240, "idle", false, "", "default", "legacy-admin"],
      ["clean-demo", "~/work/clean-demo", "Go", "clean-demo", "main", false, 17, 0, 64, 36, 0, "无项目内构建产物", 4, "clean", false, "", "default", "clean-demo"],
    ];
    return P.map((r, i) => projectFromTuple(r, i));
  }
  function projectFromTuple(r, i) {
    const [name, path, eco, repo, branch, isWorktree, src, build, deps, other, cleanable, cleanLabel, activityDays, status, prot, protReason, targetKind, repoName] = r;
    return {
      id: "p-" + name, name, path, root: path.startsWith("~/work") ? "~/work" : "~/Develop",
      eco, repo, repoName: repoName || name, branch, isWorktree: !!isWorktree,
      components: { source: mb(src), build: mb(build), deps: mb(deps), other: mb(other) },
      total: mb(src + build + deps + other),
      cleanable: mb(cleanable), cleanLabel, activityDays, activity: activityLabel(activityDays),
      status, protected: !!prot, protectedReason: protReason || "", targetKind: targetKind || "default",
      rustScenario: null, cleanedAt: null, userProtected: !!prot && status === "protected",
      eligible: false, // computed below
    };
  }
  function activityLabel(days) {
    if (days <= 0) return "今天";
    if (days === 1) return "昨天";
    if (days < 30) return days + " 天前";
    return Math.floor(days / 30) + " 个月前";
  }
  function finalizeProjects(list) {
    list.forEach((p) => {
      p.total = p.components.source + p.components.build + p.components.deps + p.components.other;
      // 可清理估算：Rust 为增量缓存；其他生态为各自依赖/构建缓存（R2 支持）
      p.reclaimable = p.status === "protected" ? 0 : p.cleanable;
      p.eligible = p.cleanable > 0 && p.status !== "protected" && p.status !== "building" && p.status !== "unknown" && p.status !== "clean";
      p.r1Eligible = p.eligible && p.eco === "Rust";
    });
    return list;
  }
  function scenarioFor(projectId) {
    return {
      "p-muxlayer-core": "muxlayer-normal",
      "p-codeleveler": "codeleveler-workspace",
      "p-agentgate-proxy": "agentgate-multi-profile",
      "p-meshvia-node": "meshvia-custom-target",
      "p-builddir-demo": "builddir-custom",
      "p-tiny-cli": "tiny-keep-binary",
      "p-shared-target-lab": "shared-target",
      "p-unknown-state-demo": "unknown-state",
      "p-client-secret-project": "all-protected",
      "p-clean-demo": "empty-target",
    }[projectId] || null;
  }
  function genProjects(n) {
    const names = ["nebula-api", "orbit-web", "quantum-db", "pixel-engine", "lumen-cli", "vector-search", "delta-stream", "cascade-ui", "matrix-auth", "echo-worker", "prism-cache", "atlas-queue", "zenith-blog", "flux-compiler", "solace-sync", "vertex-ml", "harbor-monitor", "ridge-scraper", "willow-labs", "cobalt-tools"];
    const ecos = ["Rust", "Node", "Go", "Python", "Swift"];
    const statuses = ["active", "idle", "idle", "idle", "building", "protected", "unknown", "clean"];
    const out = [];
    for (let i = 0; i < n; i++) {
      const nm = names[i % names.length] + "-" + String(i + 1).padStart(3, "0");
      const eco = ecos[i % ecos.length];
      const st = statuses[(i * 7) % statuses.length];
      const seed = (i * 37 + 11) % 100;
      const build = eco === "Rust" ? mb(120 + seed * 18) : mb(30 + seed * 4);
      const deps = eco === "Node" ? mb(180 + seed * 16) : mb(20 + seed * 5);
      const inc = eco === "Rust" && st !== "clean" ? mb(40 + (seed % 40) * 11) : eco === "Node" ? deps : mb(Math.max(0, Math.round((build / MB) * 0.3)));
      const path = (i % 3 === 0 ? "~/work/" : "~/Develop/") + nm;
      const rec = { name: nm, path, eco, repo: nm, branch: (i % 5 === 0 ? "feat/long-running-branch-name-" : "main"), isWorktree: false };
      const p = projectFromTuple([
        nm, path, eco, nm, rec.branch, false,
        Math.round(8 + seed * 0.4), Math.round(build / MB), Math.round(deps / MB), Math.round(60 + seed * 3),
        st === "protected" ? Math.round(inc / MB) : st === "clean" ? 0 : Math.round(inc / MB),
        eco === "Rust" ? "Rust 增量缓存" : eco === "Node" ? "node_modules（需重新安装）" : eco === "Python" ? "__pycache__ 与测试缓存" : eco === "Swift" ? ".build 构建产物" : "bin 产物",
        (i * 13) % 90, st, st === "protected", st === "protected" ? "用户保护项目" : "", "default", nm,
      ], i);
      p.generated = true;
      p.root = path.startsWith("~/work") ? "~/work" : "~/Develop";
      out.push(p);
    }
    return finalizeProjects(out);
  }

  // ───────────────────────── Worktree（3 仓库，27 个） ─────────────────────────
  function wt(repo, name, branch, head, o) {
    const ignored = o.ignored || [];
    return {
      id: "wt-" + repo.toLowerCase() + "-" + name, repo, name,
      path: o.path || ("~/Develop/" + repo + "/" + (o.main ? "" : ".worktrees/" + name)),
      branch, head: head || (o.main ? "7f3a2c1" : "1a07c9e"),
      main: !!o.main, locked: !!o.locked, lockedReason: o.lockedReason || "",
      detached: !!o.detached, dirty: o.dirty || 0, staged: o.staged || 0, untracked: o.untracked || 0,
      ignored, ignoredRegen: ignored.filter((i) => i.kind === "regen").length,
      ignoredProtected: ignored.filter((i) => i.kind === "protected").length,
      integration: o.integration || "unmerged", evidence: o.evidence || null,
      activeAgent: o.activeAgent || "idle", building: !!o.building,
      registrationIssue: !!o.registrationIssue, externalUnavailable: !!o.externalUnavailable,
      submoduleIssue: !!o.submoduleIssue, dirChanged: !!o.dirChanged, prunable: !!o.prunable,
      userProtected: !!o.userProtected, protectedReason: o.protectedReason || "",
      build: mb(o.build || 0), source: mb(o.source || 0), other: mb(o.other || 0),
      activityDays: o.activityDays ?? 3, activity: activityLabel(o.activityDays ?? 3),
      scenario: o.scenario || null, removed: false,
      // derived:
      total: 0, buildEligible: false, removable: false, tier: "unmerged", reasons: [], recommend: "",
    };
  }
  function defaultWorktrees() {
    const list = [
      // ── CodeLeveler (10) ──
      wt("CodeLeveler", "CodeLeveler", "main", "7f3a2c1", { main: true, path: "~/Develop/CodeLeveler", integration: "main", evidence: { type: "main", text: "仓库主工作树" }, build: 1900, source: 520, other: 1040, activityDays: 0 }),
      wt("CodeLeveler", "CodeLeveler-r4", "feat/r4-cache", "c41d8e2", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先（fast-forward 合并记录）" }, build: 940, source: 410, other: 200, activityDays: 2, scenario: "clean-integrated" }),
      wt("CodeLeveler", "CodeLeveler-bot", "chore/bot-deps", "b2e9f10", { integration: "unmerged", evidence: { type: null, text: "领先 main 2 个提交，未找到集成证据" }, build: 210, source: 60, other: 40, activityDays: 1 }),
      wt("CodeLeveler", "CodeLeveler-mindspace", "feat/mindspace", "9a4b7c3", { integration: "suspect", evidence: { type: "patch-id", text: "整段改动与 main 上的提交补丁等价（仅内容证据，非提交祖先关系）" }, build: 318, source: 140, other: 60, activityDays: 4 }),
      wt("CodeLeveler", "CodeLeveler-env", "feat/env-sync", "e77c1a0", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, ignored: [{ name: ".env", kind: "protected", size: 2 * 1024 }], build: 820, source: 120, other: 50, activityDays: 4 }),
      wt("CodeLeveler", "CodeLeveler-signing", "feat/signing", "f1c2d3e", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, ignored: [{ name: "release-key.pem", kind: "protected", size: 4 * 1024 }], build: 420, source: 90, other: 30, activityDays: 3 }),
      wt("CodeLeveler", "CodeLeveler-dirty", "fix/parser", "3c9d1f2", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, dirty: 2, build: 260, source: 70, other: 20, activityDays: 1 }),
      wt("CodeLeveler", "CodeLeveler-untracked", "test/experiment", "5d0e8f1", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, untracked: 1, build: 84, source: 40, other: 10, activityDays: 2 }),
      wt("CodeLeveler", "CodeLeveler-staged", "refactor/cleanup", "6e1f2a3", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, staged: 1, build: 140, source: 60, other: 30, activityDays: 0 }),
      wt("CodeLeveler", "CodeLeveler-building", "feat/ui-pass", "2b3c4d5", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, building: true, build: 720, source: 130, other: 50, activityDays: 0 }),
      // ── AgentGate (9) ──
      wt("AgentGate", "AgentGate", "main", "8b1c2d3", { main: true, path: "~/Develop/AgentGate", integration: "main", evidence: { type: "main", text: "仓库主工作树" }, build: 1620, source: 480, other: 820, activityDays: 0 }),
      wt("AgentGate", "AgentGate-network", "feat/net-sampling", "a4f5e6d", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先（merge commit 合并）" }, build: 512, source: 210, other: 90, activityDays: 3, scenario: "clean-integrated" }),
      wt("AgentGate", "AgentGate-test", "test/session-replay", "7c8d9e0", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, ignored: [{ name: "target/debug/.fingerprint", kind: "regen", size: 48 * MB }], build: 640, source: 150, other: 60, activityDays: 5 }),
      wt("AgentGate", "AgentGate-old", "chore/old-tools", "—", { integration: "integrated", evidence: { type: "ancestry", text: "分支已合并" }, prunable: true, path: "~/Develop/AgentGate-old", build: 0, source: 0, other: 0, activityDays: 30 }),
      wt("AgentGate", "AgentGate-docs", "docs/user-guide", "d2e3f4a", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, userProtected: true, protectedReason: "用户永久保护目录（设置 › 保护规则）", build: 190, source: 30, other: 12, activityDays: 7 }),
      wt("AgentGate", "AgentGate-agentloop", "feat/agent-loop", "e3f4a5b", { integration: "suspect", evidence: { type: "squash", text: "内容等价：与 main 上的 squash 合并结果一致（仅内容证据）" }, activeAgent: "active", build: 410, source: 160, other: 50, activityDays: 0 }),
      wt("AgentGate", "AgentGate-external", "feat/external-agent", "f4a5b6c", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, activeAgent: "unknown", build: 330, source: 95, other: 30, activityDays: 1 }),
      wt("AgentGate", "AgentGate-sub", "fix/submodule", "a5b6c7d", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, submoduleIssue: true, build: 280, source: 110, other: 20, activityDays: 6 }),
      wt("AgentGate", "AgentGate-extdisk", "chore/backup", "b6c7d8e", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, externalUnavailable: true, path: "/Volumes/Backup/AgentGate-backup", build: 0, source: 0, other: 0, activityDays: 18 }),
      // ── MeshVia (8) ──
      wt("MeshVia", "MeshVia", "main", "c7d8e9f", { main: true, path: "~/Develop/MeshVia", integration: "main", evidence: { type: "main", text: "仓库主工作树" }, build: 1240, source: 510, other: 520, activityDays: 0 }),
      wt("MeshVia", "MeshVia-r9", "release/r9", "d8e9f0a", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先（fast-forward）" }, build: 1120, source: 240, other: 110, activityDays: 6 }),
      wt("MeshVia", "MeshVia-ssh", "feat/ssh-tunnel", "e9f0a1b", { integration: "suspect", evidence: { type: "merge-tree", text: "模拟合并未引入新增内容（内容层面疑似已集成，需人工确认）" }, build: 600, source: 170, other: 60, activityDays: 8 }),
      wt("MeshVia", "MeshVia-detached", "（Detached HEAD）", "f0a1b2c", { detached: true, integration: "unknown", evidence: { type: null, text: "Detached HEAD，无法对应到分支" }, build: 260, source: 80, other: 30, activityDays: 11 }),
      wt("MeshVia", "MeshVia-locked", "release/lock", "a1b2c3d", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, locked: true, lockedReason: "在另一台设备上使用", build: 420, source: 100, other: 60, activityDays: 12 }),
      wt("MeshVia", "MeshVia-dirchanged", "feat/changed", "b2c3d4e", { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, dirChanged: true, build: 180, source: 70, other: 20, activityDays: 5 }),
      wt("MeshVia", "MeshVia-reg", "feat/reg-issue", "c3d4e5f", { integration: "unknown", evidence: { type: null, text: "Git 注册信息异常，无法确认工作树归属" }, registrationIssue: true, build: 150, source: 60, other: 15, activityDays: 9 }),
      wt("MeshVia", "MeshVia-scratch", "tmp/scratch", "d4e5f6a", { integration: "suspect", evidence: { type: "tree", text: "目录树内容与 main 一致（仅内容证据）" }, dirty: 1, untracked: 2, build: 60, source: 30, other: 10, activityDays: 2 }),
    ];
    return list.map(finalizeWorktree);
  }
  function genWorktrees(n) {
    const base = defaultWorktrees();
    if (n <= base.length) return base.slice(0, n);
    const repos = ["CodeLeveler", "AgentGate", "MeshVia"];
    const templates = [
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, build: 320 },
      { integration: "unmerged", evidence: { type: null, text: "领先基准分支，未找到集成证据" }, build: 180 },
      { integration: "suspect", evidence: { type: "patch-id", text: "补丁等价（仅内容证据，需人工审查）" }, build: 420 },
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, ignored: [{ name: ".env", kind: "protected", size: 2048 }], build: 510 },
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, dirty: 1, build: 260 },
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, locked: true, build: 300 },
      { integration: "unknown", evidence: { type: null, text: "无法确认" }, detached: true, build: 220 },
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, building: true, build: 640 },
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, activeAgent: "active", build: 380 },
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, activeAgent: "unknown", build: 290 },
      { integration: "suspect", evidence: { type: "squash", text: "squash 内容等价（仅内容证据）" }, build: 340 },
      { integration: "integrated", evidence: { type: "ancestry", text: "分支尖端是 main 的祖先" }, build: 120 },
    ];
    for (let i = base.length; i < n; i++) {
      const repo = repos[i % repos.length];
      const t = templates[(i * 7) % templates.length];
      const o = Object.assign({}, t, { build: t.build + (i % 5) * 24, source: 60 + (i % 9) * 8, other: 40 + (i % 7) * 6, activityDays: (i * 3) % 40 });
      outPush(repo, i, o);
    }
    function outPush(repo, i, o) {
      const name = repo + "-task-" + String(i).padStart(3, "0");
      const branch = (o.integration === "integrated" ? "feat/" : o.integration === "suspect" ? "fix/" : "chore/") + "task-" + i + (i % 9 === 0 ? "-long-running-branch-name-for-layout" : "");
      base.push(finalizeWorktree(wt(repo, name, branch, "a" + String(1000000 + i * 7919).slice(0, 6), o)));
    }
    return base.slice(0, n);
  }
  function finalizeWorktree(w) {
    w.total = w.build + w.source + w.other;
    const reasons = [];
    if (w.main) reasons.push(["主工作树", "主工作树不可移除，可在其中清理构建产物"]);
    if (w.locked) reasons.push(["已锁定", "已被锁定" + (w.lockedReason ? "：" + w.lockedReason : "") + "，移除前需先解锁"]);
    if (w.detached) reasons.push(["Detached HEAD", "分离的 HEAD 不属于任何分支，请先创建分支或导出提交"]);
    if (w.dirty > 0) reasons.push(["未提交修改", `有 ${w.dirty} 处未提交的修改`]);
    if (w.staged > 0) reasons.push(["暂存区修改", `有 ${w.staged} 处已暂存的修改`]);
    if (w.untracked > 0) reasons.push(["未跟踪文件", `有 ${w.untracked} 个未跟踪文件`]);
    w.ignored.filter((i) => i.kind === "protected").forEach((ig) => reasons.push(["受保护文件", `发现需要保留的本地文件：${ig.name}（永久保护，不会被移动或删除）`]));
    if (w.submoduleIssue) reasons.push(["子模块异常", "子模块状态异常，无法确认移除是否安全"]);
    if (w.registrationIssue) reasons.push(["Git 注册异常", "无法确认该 Worktree 的 Git 注册关系"]);
    if (w.externalUnavailable) reasons.push(["外置磁盘不可用", "该 Worktree 位于未挂载/不可用的外置磁盘，不能处理其记录"]);
    if (w.dirChanged) reasons.push(["目录已变化", "扫描后目录内容发生了变化，需要重新检查"]);
    if (w.prunable) reasons.push(["目录缺失", "目录已不存在，只剩下 Git 注册记录（可单独清理记录）"]);
    if (w.userProtected) reasons.push(["用户永久保护", w.protectedReason || "用户在保护规则中标记了此目录"]);
    if (w.building) reasons.push(["正在编译", "该 Worktree 正在编译，暂时无法处理"]);
    if (w.activeAgent === "active") reasons.push(["活跃任务", "MuxLayer 管理的会话正在此目录工作（已确认活跃）"]);
    if (w.integration === "unmerged") reasons.push(["未集成", "分支还有未合并提交，请先合并或推送"]);
    if (w.integration === "unknown") reasons.push(["无法确认", "无法确认该分支是否已集成到基准分支"]);
    if (w.integration === "suspect") reasons.push(["疑似已集成（仅内容证据）", "检测到内容等价的集成线索，但它不是提交历史证据；默认不自动移除，仅供人工审查"]);
    w.reasons = reasons;

    // 层级：integrated=明确已集成；suspect=疑似；unmerged=未集成；unknown=无法确认
    w.tier = w.main ? "main" : w.integration === "integrated" ? "integrated" : w.integration === "suspect" ? "suspect" : w.integration === "unmerged" ? "unmerged" : "unknown";

    // 可移除：仅明确已集成（提交祖先关系）且无任何阻止条件
    const hardBlocks = w.main || w.locked || w.detached || w.dirty || w.staged || w.untracked ||
      w.ignoredProtected > 0 || w.submoduleIssue || w.registrationIssue || w.externalUnavailable ||
      w.dirChanged || w.prunable || w.userProtected || w.building || w.activeAgent === "active";
    w.removable = !hardBlocks && w.integration === "integrated";
    // 外部 Agent 状态未知：不阻断，但确认时必须强提示
    w.needsExternalWarning = w.activeAgent === "unknown";

    // 构建产物可清理（R1 允许的安全子集）
    w.buildBlockReason = "";
    if (w.building) w.buildBlockReason = "正在编译，暂时无法清理构建产物";
    else if (w.externalUnavailable) w.buildBlockReason = "外置磁盘不可用";
    else if (w.registrationIssue) w.buildBlockReason = "Git 注册异常，无法确认目录归属";
    else if (w.dirChanged) w.buildBlockReason = "目录已变化，需要重新检查";
    else if (w.userProtected) w.buildBlockReason = "用户永久保护目录";
    else if (w.activeAgent === "active") w.buildBlockReason = "有活跃任务正在使用";
    else if (w.prunable) w.buildBlockReason = "目录不存在";
    else if (w.build <= 0) w.buildBlockReason = "没有可清理的构建产物";
    w.buildEligible = w.build > 0 && !w.buildBlockReason;
    w.buildCleanable = w.buildEligible ? w.build : 0;

    // 推荐文案
    if (w.main) w.recommend = { text: "主工作树 · 仅可清理构建产物", tone: "neutral" };
    else if (w.removable) w.recommend = { text: "可移除（保留分支）", tone: "live" };
    else if (w.locked) w.recommend = { text: "已锁定 · 阻止移除", tone: "bad" };
    else if (w.detached) w.recommend = { text: "Detached HEAD · 阻止移除", tone: "bad" };
    else if (w.activeAgent === "active") w.recommend = { text: "活跃任务 · 阻止移除", tone: "bad" };
    else if (w.ignoredProtected > 0) w.recommend = { text: "含受保护文件 · 阻止移除", tone: "warn" };
    else if (w.building) w.recommend = { text: "正在编译 · 阻止处理", tone: "warn" };
    else if (w.dirty > 0 || w.staged > 0 || w.untracked > 0) w.recommend = { text: "有未提交更改 · 阻止移除", tone: "warn" };
    else if (w.prunable) w.recommend = { text: "失效记录 · 可清理注册记录", tone: "wait" };
    else if (w.integration === "suspect") w.recommend = { text: "需人工审查 · 不自动移除", tone: "warn" };
    else if (w.integration === "unmerged") w.recommend = { text: "未合入 · 阻止移除", tone: "bad" };
    else if (w.userProtected) w.recommend = { text: "用户保护 · 阻止移除", tone: "bad" };
    else if (w.submoduleIssue) w.recommend = { text: "子模块异常 · 阻止移除", tone: "bad" };
    else if (w.registrationIssue) w.recommend = { text: "Git 注册异常 · 阻止移除", tone: "bad" };
    else if (w.externalUnavailable) w.recommend = { text: "外置盘不可用 · 阻止移除", tone: "bad" };
    else if (w.dirChanged) w.recommend = { text: "目录已变化 · 重新检查", tone: "warn" };
    else if (w.integration === "unknown") w.recommend = { text: "无法确认 · 阻止移除", tone: "bad" };
    else w.recommend = { text: "需人工确认 · 阻止移除", tone: "warn" };
    return w;
  }

  // ───────────────────────── 应用（15 个 + 2 个已卸载残留） ─────────────────────────
  const APP_DEFS = [
    { id: "studio", icon: "ES", name: "Example Studio", dev: "Example Labs · Team EXMPL12345", ver: "4.2.1", source: "DMG", kind: "normal", bundle: 208, cache: 64, logs: 12, http: 6, prefs: 0.024, support: 92, container: 0, login: 0.004, helpers: 1.2, uncertain: 1.3, daemon: 0, running: false, last: "3 天前", tag: "可卸载" },
    { id: "inkwell", icon: "In", name: "Inkwell", dev: "Inkwell Labs", ver: "3.8.2", source: "DMG", kind: "electron", bundle: 412, cache: 180, logs: 24, http: 8, prefs: 0.032, support: 260, container: 0, login: 0.004, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "2 天前", tag: "Electron 应用" },
    { id: "taskpilot", icon: "Tp", name: "TaskPilot", dev: "Pilot Works Inc.", ver: "2.11.0", source: "App Store", kind: "appstore", bundle: 286, cache: 96, logs: 8, http: 4, prefs: 0.018, support: 0, container: 128, login: 0.004, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "5 天前", tag: "App Store 沙盒应用" },
    { id: "devbox", icon: "Db", name: "DevBox", dev: "DevBox Community", ver: "1.24.0", source: "Homebrew Cask", kind: "brew", bundle: 1180, cache: 310, logs: 18, http: 6, prefs: 0.02, support: 420, container: 0, login: 0, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "昨天", tag: "Homebrew 安装" },
    { id: "docker", icon: "Dk", name: "Docker Desktop", dev: "Docker Inc.", ver: "4.38.0", source: "DMG", kind: "official", bundle: 1840, cache: 220, logs: 40, http: 12, prefs: 0.02, support: 2140, container: 0, login: 0.004, helpers: 0, uncertain: 0, daemon: 1, running: true, last: "正在运行", tag: "需要官方卸载程序", official: true, userDataNote: "包含容器镜像与数据卷（用户数据）" },
    { id: "slackly", icon: "Sl", name: "Slackly", dev: "Slackly Corp", ver: "4.40.1", source: "DMG", kind: "shared", bundle: 368, cache: 140, logs: 30, http: 10, prefs: 0.026, support: 1900, container: 210, login: 0.004, helpers: 0, uncertain: 2.2, daemon: 0, running: true, last: "正在运行", tag: "运行中 · 含共享数据", sharedKey: "group.teamworkspace.shared", sharedWith: ["cloudsync"] },
    { id: "vaultguard", icon: "Vg", name: "VaultGuard", dev: "Agile Vault", ver: "8.11.2", source: "DMG", kind: "password", bundle: 310, cache: 0, logs: 2, http: 0, prefs: 0.02, support: 48, container: 0, login: 0.004, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "今天", tag: "凭据类应用 · 受保护", protected: true, protectedReason: "密码与凭据管理应用：默认受保护，不参与批量卸载" },
    { id: "syssettings", icon: "Ss", name: "系统设置", dev: "Apple", ver: "27.0", source: "系统", kind: "system", bundle: 48, cache: 0, logs: 0, http: 0, prefs: 0, support: 0, container: 0, login: 0, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "今天", tag: "系统应用 · 受保护", system: true },
    { id: "muxlayer", icon: "Mu", name: "MuxLayer", dev: "当前应用", ver: "2.0.22", source: "DMG", kind: "self", bundle: 96, cache: 0, logs: 12, http: 0, prefs: 0.02, support: 0, container: 0, login: 0, helpers: 0, uncertain: 0, daemon: 0, running: true, last: "正在运行", tag: "当前应用 · 禁止卸载", self: true },
    { id: "cloudsync", icon: "Cs", name: "CloudSync", dev: "CloudSync Ltd.", ver: "5.2.0", source: "DMG", kind: "shared", bundle: 156, cache: 60, logs: 10, http: 2, prefs: 0.016, support: 320, container: 90, login: 0.004, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "4 天前", tag: "共享数据 · 需注意", sharedKey: "group.teamworkspace.shared", sharedWith: ["slackly"] },
    { id: "framekit", icon: "Fk", name: "FrameKit", dev: "FrameKit Design", ver: "124.0", source: "App Store", kind: "appstore", bundle: 220, cache: 40, logs: 6, http: 3, prefs: 0.012, support: 0, container: 64, login: 0, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "12 天前", tag: "App Store 沙盒应用" },
    { id: "quickvpn", icon: "Qv", name: "QuickVPN", dev: "QuickNet Systems", ver: "3.4.1", source: "PKG", kind: "official", bundle: 88, cache: 18, logs: 14, http: 0, prefs: 0.012, support: 24, container: 0, login: 0.004, helpers: 0, uncertain: 0, daemon: 1, running: false, last: "6 天前", tag: "需要官方卸载程序", official: true },
    { id: "terminalx", icon: "Tx", name: "TerminalX", dev: "Open Tools", ver: "2.9.0", source: "DMG", kind: "normal", bundle: 112, cache: 32, logs: 4, http: 0, prefs: 0.03, support: 48, container: 0, login: 0, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "今天", tag: "可卸载" },
    { id: "notely", icon: "Nt", name: "Notely", dev: "Notely Studio", ver: "1.18.4", source: "App Store", kind: "appstore", bundle: 142, cache: 28, logs: 4, http: 2, prefs: 0.012, support: 0, container: 86, login: 0, helpers: 0, uncertain: 0, daemon: 0, running: false, last: "昨天", tag: "App Store 沙盒应用" },
  ];
  function sectionDefs(app) {
    // 分组：每组 items 由 app 数值生成；默认选择随模式在 model 中计算
    const a = app;
    const secs = [];
    secs.push({
      id: "bundle", title: "应用本体", hint: "应用 Bundle；移除后应用将从系统消失",
      items: [{
        id: a.id + ":bundle", kind: "bundle", name: a.path || ("/Applications/" + a.name + ".app"), path: a.path || ("/Applications/" + a.name + ".app"),
        size: mb(a.bundle), tier: "bundle", evidence: "应用路径（Bundle 本体）", ev: "exact", risk: "应用本体", impact: "移入隔离区（未释放空间）；可恢复",
      }],
    });
    const simple = [
      ["cache", "缓存", "可再生缓存，应用重新生成", "A 可再生", "exact", "精确 Bundle ID"],
      ["logs", "日志", "应用日志文件", "A 可再生", "exact", "精确 Bundle ID"],
      ["http", "HTTP 缓存", "HTTP 缓存与存储", "A 可再生", "exact", "精确 Bundle ID"],
    ];
    const items1 = simple.filter(([k]) => a[k] > 0).map(([k, title, risk, tier, ev, evidence]) => ({
      id: a.id + ":" + k, kind: k, name: "com." + a.id + ".data " + title, path: "~/Library/" + (k === "cache" ? "Caches" : k === "logs" ? "Logs" : "HTTPStorages") + "/com." + a.id + ".data",
      size: mb(a[k]), tier, evidence, ev, risk, impact: "移入隔离区（可恢复；不立即释放空间）",
    }));
    if (items1.length) secs.push({ id: "regen", title: "缓存与日志", hint: "可再生，默认在深度卸载中勾选", items: items1 });

    const dataItems = [];
    if (a.prefs > 0) dataItems.push({ id: a.id + ":prefs", kind: "prefs", name: "com." + a.id + ".data.plist", path: "~/Library/Preferences/com." + a.id + ".data.plist", size: mb(a.prefs), tier: "D 应用数据", evidence: "精确 Bundle ID", ev: "exact", risk: "用户偏好设置", impact: "移入隔离区；恢复后设置还原" });
    if (a.support > 0) dataItems.push({ id: a.id + ":support", kind: "support", name: a.id + "-data", path: "~/Library/Application Support/" + a.id + "-data", size: mb(a.support), tier: "D 应用数据", evidence: "精确 Bundle ID", ev: "exact", risk: a.userDataNote || "可能包含本地数据或账户信息", impact: "移入隔离区；清空后不可恢复" });
    if (a.container > 0) dataItems.push({ id: a.id + ":container", kind: "container", name: a.id, path: "~/Library/Containers/" + a.id, size: mb(a.container), tier: "D 应用数据", evidence: "容器元数据标识符匹配", ev: "exact", risk: "沙盒应用个人数据", impact: "移入隔离区；可能包含文档/账户数据" });
    if (dataItems.length) secs.push({ id: "appdata", title: "应用数据与设置", hint: "深度卸载默认不勾选；逐项确认", items: dataItems });

    const sys = [];
    if (a.login > 0) sys.push({ id: a.id + ":login", kind: "login", name: "com." + a.id + ".updater.plist", path: "~/Library/LaunchAgents/com." + a.id + ".updater.plist", size: mb(a.login), tier: "D 应用数据", evidence: "LaunchAgent 配置指向应用 Bundle 内程序", ev: "strong", risk: "登录项（用户级）", impact: "移入隔离区；应用重新安装后可恢复" });
    if (a.daemon > 0) sys.push({ id: a.id + ":daemon", kind: "daemon", name: "系统级后台服务 / Helper", path: "/Library/LaunchDaemons/com." + a.id + ".helper.plist", size: 8 * MB, tier: "需管理员权限", evidence: "LaunchDaemon（系统级路径）", ev: "strong", risk: "需要管理员权限；MuxLayer 不会自动提权", impact: "将跳过并提示使用官方卸载程序", requiresAdmin: true, selectable: false });
    if (a.helpers > 0) sys.push({ id: a.id + ":helpers", kind: "helpers", name: "辅助组件", path: "/Applications/" + a.name + ".app/Contents/Library/LoginItems/", size: mb(a.helpers), tier: "D 应用数据", evidence: "Bundle 内辅助程序", ev: "exact", risk: "随应用本体一起移除", impact: "应用本体移除时一并隔离" });
    if (a.official) sys.push({ id: a.id + ":official", kind: "official", name: "官方卸载程序", path: "/Applications/" + a.name + ".app/Contents/Helpers/" + a.name + " Uninstaller", size: 0, tier: "官方流程", evidence: "检测到应用自带卸载程序", ev: "exact", risk: "需要官方卸载流程", impact: "请使用官方卸载程序；删除应用本体不代表驱动/扩展已卸载", officialOnly: true, selectable: false });
    if (sys.length) secs.push({ id: "system", title: "登录项、后台服务与辅助组件", hint: "系统级项目需要管理员权限，将跳过并说明", items: sys });

    if (a.sharedKey) {
      secs.push({
        id: "shared", title: "共享容器（禁止删除）", hint: "与其他应用共用，不能随单个应用删除",
        items: [{ id: a.id + ":shared", kind: "shared", name: a.sharedKey, path: "~/Library/Group Containers/" + a.sharedKey, size: mb(620), tier: "共享", evidence: "App Group entitlement 共享（" + a.sharedWith.map((x) => x).join("、") + " 也使用）", ev: "strong", risk: "共享数据；删除会影响其他应用", impact: "禁止删除", sharedKey: a.sharedKey, sharedWith: a.sharedWith, selectable: false }],
      });
    }
    if (a.uncertain > 0) {
      secs.push({
        id: "uncertain", title: "无法确认归属", hint: "名称相似，未找到归属证据；默认不勾选", items: [{ id: a.id + ":uncertain", kind: "uncertain", name: "疑似 " + a.name + " 相关数据目录", path: "~/Library/Application Support/" + a.name + "Backup", size: mb(a.uncertain), tier: "不确定", evidence: "名称相似（启发式，无归属证据）", ev: "heuristic", risk: "无法确认归属；可能属于其他应用或用户数据", impact: "仅逐项确认后移入隔离区；建议保留" }],
      });
    }
    return secs;
  }
  function finalizeApp(a) {
    const path = "/Applications/" + a.name + ".app";
    const app = Object.assign({ path, running: !!a.running, official: !!a.official, system: !!a.system, self: !!a.self, protected: !!a.protected, protectedReason: a.protectedReason || "" }, a);
    app.sections = sectionDefs(app);
    const confirmed = app.sections.filter((s) => ["regen", "appdata", "system"].includes(s.id)).flatMap((s) => s.items).filter((it) => ["exact", "strong"].includes(it.ev) && !it.requiresAdmin && !it.officialOnly && !it.sharedKey && it.tier !== "不确定").reduce((n, it) => n + it.size, 0);
    app.confirmedAssoc = confirmed;
    app.total = mb(app.bundle) + confirmed;
    app.sharedSize = app.sharedKey ? mb(620) : 0;
    app.uncertainSize = mb(app.uncertain || 0);
    app.batchEligible = !app.system && !app.self && !app.protected && !app.running && !app.official && app.kind !== "leftover";
    app.batchReason = app.system ? "系统应用受保护" : app.self ? "当前应用，禁止卸载" : app.protected ? "凭据类应用受保护" : app.running ? "应用正在运行，请先退出" : app.official ? "请使用官方卸载程序" : "";
    app.statusTag = app.running ? "运行中" : app.system ? "系统应用" : app.self ? "当前应用" : app.protected ? "受保护" : app.official ? "官方卸载" : "可卸载";
    return app;
  }
  function defaultApps() { return APP_DEFS.map(finalizeApp); }
  function genApps(n) {
    const base = defaultApps();
    const prefixes = ["Nova", "Pulse", "Quill", "Lumen", "Atlas", "Echo", "Orbit", "Prism", "Zephyr", "Cobalt"];
    const kinds = [["normal", "DMG"], ["electron", "DMG"], ["appstore", "App Store"], ["brew", "Homebrew Cask"], ["normal", "DMG"]];
    for (let i = 0; base.length < n; i++) {
      const [kind, source] = kinds[i % kinds.length];
      const nm = prefixes[i % prefixes.length] + " " + (i + 1);
      const id = "gen" + i;
      base.push(finalizeApp({
        id, icon: nm.slice(0, 2).replace(/[^A-Za-z]/g, "X"), name: nm, dev: "Demo Software " + (i % 17), ver: "1." + (i % 9) + ".0", source, kind,
        bundle: 40 + (i * 13) % 400, cache: (i * 7) % 90, logs: (i * 3) % 20, http: (i % 5), prefs: 0.02, support: (i * 11) % 120, container: kind === "appstore" ? 20 + (i % 60) : 0,
        login: i % 4 === 0 ? 0.004 : 0, helpers: 0, uncertain: i % 6 === 0 ? 1 : 0, daemon: 0,
        running: i % 11 === 0, last: activityLabel(i % 60), tag: kind === "electron" ? "Electron 应用" : kind === "appstore" ? "App Store 沙盒应用" : kind === "brew" ? "Homebrew 安装" : "可卸载",
      }));
    }
    return base.slice(0, n);
  }
  const LEFTOVERS = [
    { id: "leftover-legacypad", icon: "Lp", name: "LegacyPad（已卸载）", dev: "Legacy Software", ver: "—", source: "残留", kind: "leftover", bundle: 0, tag: "已卸载 · 有残留", last: "约 6 个月前卸载", leftovers: [
      { id: "lp:cache", section: "缓存", name: "com.legacypad.pad", path: "~/Library/Caches/com.legacypad.pad", size: mb(86), evidence: "精确 Bundle ID · 未找到对应应用", ev: "exact", selectable: true },
      { id: "lp:prefs", section: "偏好设置", name: "com.legacypad.pad.plist", path: "~/Library/Preferences/com.legacypad.pad.plist", size: mb(0.012), evidence: "精确 Bundle ID · 未找到对应应用", ev: "exact", selectable: true },
      { id: "lp:support", section: "应用支持数据", name: "LegacyPad", path: "~/Library/Application Support/LegacyPad", size: mb(120), evidence: "名称匹配（弱证据）", ev: "heuristic", selectable: true },
      { id: "lp:uncertain", section: "无法确认", name: "LegacyPad Backups", path: "~/Library/Application Support/LegacyPad Backups", size: mb(42), evidence: "名称相似（无归属证据，建议保留）", ev: "heuristic", selectable: true },
    ] },
    { id: "leftover-oldnote", icon: "On", name: "OldNote（已卸载）", dev: "OldNote Studio", ver: "—", source: "残留", kind: "leftover", bundle: 0, tag: "已卸载 · 有残留", last: "约 1 年前卸载", leftovers: [
      { id: "on:support", section: "应用支持数据", name: "OldNote", path: "~/Library/Application Support/OldNote", size: mb(412), evidence: "名称相似 · 无法找到归属证据", ev: "heuristic", selectable: true },
      { id: "on:cache", section: "缓存", name: "com.oldnote.app", path: "~/Library/Caches/com.oldnote.app", size: mb(64), evidence: "精确 Bundle ID · 未找到对应应用", ev: "exact", selectable: true },
    ] },
  ];

  // ───────────────────────── 智能清理 ─────────────────────────
  const SMART_ITEMS = [
    { id: "s-app-cache", group: "recommended", name: "应用缓存（未运行的应用）", path: "~/Library/Caches/<bundle-id>", size: mb(1270), reason: "可自动重建 · 12 个未运行应用 · 来源已确认", impact: "直接删除并释放空间；下次使用应用时重新生成", recoverable: "不可恢复（可再生）", action: "delete", tag: "安全", selectable: true, default: true },
    { id: "s-confirmed-logs", group: "recommended", name: "已确认归属的过期日志", path: "~/Library/Logs/com.example.tool/*.log", size: mb(215), reason: "来源与归属已确认 · 30 天前 · 对应应用已退出", impact: "直接删除并释放空间；仅诊断记录", recoverable: "不可恢复（可再生）", action: "delete", tag: "安全", selectable: true, default: true },
    { id: "s-installers", group: "review", name: "旧安装包（Downloads）", path: "~/Downloads/*.dmg, *.pkg", size: mb(1208), reason: "超过 90 天的安装包 · 需重新下载", impact: "移入隔离区；清空隔离区后才释放", recoverable: "隔离区可恢复", action: "quarantine", tag: "需确认", selectable: true, default: false },
    { id: "s-browser", group: "review", name: "浏览器缓存", path: "~/Library/Caches/Google/Chrome 等", size: mb(635), reason: "需退出浏览器 · 重新打开网页会重新下载资源", impact: "移入隔离区；不影响历史与登录状态", recoverable: "隔离区可恢复", action: "quarantine", tag: "需退出应用", selectable: true, default: false },
    { id: "s-leftovers", group: "review", name: "已卸载应用残留", path: "~/Library/Application Support/OldSync 等", size: mb(420), reason: "3 个疑似残留：其中 1 个仅名称相似（启发式）", impact: "移入隔离区；启发式项需逐项确认", recoverable: "隔离区可恢复", action: "quarantine", tag: "启发式", selectable: true, default: false },
    { id: "s-temp", group: "review", name: "归属不明的日志与临时文件", path: "$TMPDIR 与 ~/Library/Logs 中未确认部分", size: mb(430), reason: "无法确认归属或是否仍被引用 · 不默认清理", impact: "移入隔离区；需逐项确认", recoverable: "隔离区可恢复", action: "quarantine", tag: "未确认归属", selectable: true, default: false },
    { id: "s-trash", group: "review", name: "废纸篓", path: "~/.Trash", size: mb(2458), reason: "清空后不可恢复 · 需单独确认", impact: "清空废纸篓后释放空间；不可恢复", recoverable: "不可恢复", action: "trash", tag: "不可恢复", selectable: true, default: false },
    { id: "s-protected-1", group: "protected", name: "应用支持数据与个人文档", path: "~/Library/Application Support、~/Documents 等", size: mb(4200), reason: "可能包含用户数据/账户信息 · 永久保护", impact: "不参与清理", recoverable: "—", action: "none", tag: "受保护", selectable: false, default: false },
    { id: "s-protected-2", group: "protected", name: "密钥、凭据与浏览器用户资料", path: "~/.ssh、Keychains、浏览器 Profile 等", size: mb(860), reason: "永久保护 · 不可清理", impact: "不参与清理", recoverable: "—", action: "none", tag: "受保护", selectable: false, default: false },
    { id: "s-protected-3", group: "protected", name: "AI Agent 会话与项目记忆", path: "~/.claude、~/.codex 等", size: mb(2951), reason: "第一版永久不清理", impact: "不参与清理", recoverable: "—", action: "none", tag: "受保护", selectable: false, default: false },
    { id: "s-unreachable-1", group: "unreachable", name: "~/Library/Safari", path: "~/Library/Safari", size: null, reason: "权限不足（受系统隐私保护）· 未计入容量", impact: "—", recoverable: "—", action: "none", tag: "无法访问", selectable: false, default: false },
    { id: "s-unreachable-2", group: "unreachable", name: "~/Library/Mail", path: "~/Library/Mail", size: null, reason: "权限不足（受系统隐私保护）· 未计入容量", impact: "—", recoverable: "—", action: "none", tag: "无法访问", selectable: false, default: false },
    { id: "s-unreachable-3", group: "unreachable", name: "~/Library/Messages", path: "~/Library/Messages", size: null, reason: "权限不足（受系统隐私保护）· 未计入容量", impact: "—", recoverable: "—", action: "none", tag: "无法访问", selectable: false, default: false },
  ];
  const SMART_SCAN_META = { entries: 1284912, durationSec: 14, deniedDirs: 3, unknownSizeNote: "3 个目录无法访问，未计入容量" };

  // ───────────────────────── Rust 场景 ─────────────────────────
  function row(id, dir, category, profile, sizeMb, status, note, tech, flags) {
    return { id, dir, category, profile, size: mb(sizeMb), status, note, tech: tech || "", flags: flags || {} };
  }
  function defaultRustScenarios() {
    const muxRows = [
      row("r-inc-d", "target/debug/incremental", "incremental", "debug", 642, "cleanable", "增量编译缓存 · 最近构建 3 天前", "2 个 crate 的增量编译单元；mtime 7 天内没有新构建", { light: true, standard: true, full: true }),
      row("r-fp", "target/debug/.fingerprint", "fingerprint", "debug", 48, "cleanable", "旧编译指纹 14 个", "指纹 JSON 与目录 mtime 超过 7 天；R1 仅统计", { standard: true, full: true }),
      row("r-build", "target/debug/build", "build", "debug", 171, "cleanable", "旧构建脚本输出", "build script 输出与 out 目录", { standard: true, full: true }),
      row("r-inc-r", "target/release/incremental", "incremental", "release", 71, "cleanable", "release 增量缓存 · 6 天前", "release 增量编译单元", { light: true, standard: true, full: true }),
      row("r-deps-d", "target/debug/deps（14 天前）", "deps", "debug", 522, "cleanable", "旧依赖构建产物", "rlib/rmeta/.d；最近依赖产物保留", { standard: true, full: true }),
      row("r-deps-r", "target/release/deps（14 天前）", "deps", "release", 512, "cleanable", "旧依赖构建产物", "release rlib/rmeta", { standard: true, full: true }),
      row("r-ex-d", "target/debug/examples + doc", "examples", "debug", 176, "cleanable", "示例与文档产物", "examples 与 rustdoc 输出", { full: true }),
      row("r-ex-r", "target/release/examples", "examples", "release", 120, "cleanable", "release 示例产物", "release examples", { full: true }),
      row("r-deps-new", "target/debug/deps（14 天内）", "deps", "debug", 70, "cleanable", "近期依赖产物", "14 天内生成的 rlib/rmeta", { full: true }),
      row("r-doc", "target/doc", "doc", "debug", 34, "cleanable", "文档产物", "rustdoc 生成物", { full: true }),
      row("r-bin-d", "target/debug/muxlayer", "binary", "debug", 12, "protected", "最终二进制 · 默认保护", "可直接运行的调试构建产物", {}),
      row("r-bin-r", "target/release/muxlayer", "binary", "release", 9, "protected", "最终二进制 · 默认保护", "可直接运行的发布构建产物", {}),
      row("r-unknown", "target/debug/notes.md", "unknown", "debug", 2, "protected", "无法识别的文件 · 默认保护", "不在 Cargo 生成物白名单内", {}),
    ];
    const mk = (id, label, o) => Object.assign({
      id, label, projectId: o.projectId, projectName: o.projectName, projectPath: o.projectPath,
      targetDir: o.targetDir || (o.projectPath + "/target"),
      buildDir: o.buildDir || o.targetDir || (o.projectPath + "/target"),
      buildDirNote: o.buildDirNote || "build_directory 与 target 相同", targetKind: o.targetKind || "default",
      toolchain: o.toolchain || "1.95.0 (stable-aarch64-apple-darwin)",
      buildState: o.buildState || "idle", buildStateText: o.buildStateText || "未在编译",
      lockText: o.lockText || "未检测到活动的构建（Cargo 构建锁未被持有）",
      rows: o.rows || muxRows, shared: !!o.shared, sharedText: o.sharedText || "",
      banner: o.banner || "",
    }, o);
    const rowsWorkspace = muxRows.map((r) => Object.assign({}, r, { id: r.id + "-ws" })).concat([
      row("r-ws-2", "target/debug/incremental（5 个 workspace 成员）", "incremental", "debug", 1280, "cleanable", "5 个成员 crate 的增量缓存", "workspace 根统一 target", { light: true, standard: true, full: true }),
    ]);
    return {
      "muxlayer-normal": mk("muxlayer-normal", "普通 Rust 项目（muxlayer-core）", { projectId: "p-muxlayer-core", projectName: "muxlayer-core", projectPath: "~/Develop/apps/muxlayer-core" }),
      "codeleveler-workspace": mk("codeleveler-workspace", "Cargo Workspace（codeleveler · 5 个成员）", { projectId: "p-codeleveler", projectName: "codeleveler", projectPath: "~/Develop/codeleveler", rows: rowsWorkspace, banner: "workspace：5 个成员 crate 共用 workspace 根 target" }),
      "agentgate-multi-profile": mk("agentgate-multi-profile", "多 Profile（agentgate-proxy）", { projectId: "p-agentgate-proxy", projectName: "agentgate-proxy", projectPath: "~/work/agentgate-proxy", rows: [
        row("mp-inc-d", "target/debug/incremental", "incremental", "debug", 412, "cleanable", "debug 增量缓存", "", { light: true, standard: true, full: true }),
        row("mp-inc-r", "target/release/incremental", "incremental", "release", 90, "cleanable", "release 增量缓存", "", { light: true, standard: true, full: true }),
        row("mp-inc-ci", "target/ci/incremental", "incremental", "custom: ci", 118, "cleanable", "自定义 profile「ci」的增量缓存", "profile.ci 自定义 profile", { light: true, standard: true, full: true }),
        row("mp-trip-d", "target/aarch64-apple-darwin/debug/incremental", "incremental", "debug · 交叉编译", 64, "cleanable", "交叉编译目录增量缓存", "target/<triple>/<profile>", { light: true, standard: true, full: true }),
        row("mp-fp", "target/debug/.fingerprint", "fingerprint", "debug", 36, "cleanable", "旧指纹", "", { standard: true, full: true }),
        row("mp-deps", "target/debug/deps（14 天前）", "deps", "debug", 420, "cleanable", "旧依赖产物", "", { standard: true, full: true }),
        row("mp-bin", "target/release/agentgate-serve", "binary", "release", 14, "protected", "最终二进制 · 默认保护", "", {}),
      ] }),
      "meshvia-custom-target": mk("meshvia-custom-target", "自定义 target 目录（meshvia-node）", { projectId: "p-meshvia-node", projectName: "meshvia-node", projectPath: "~/work/meshvia-node", targetDir: "~/work/.cargo-targets/meshvia", buildDir: "~/work/.cargo-targets/meshvia", buildDirNote: "build_directory 与 target 相同", targetKind: "custom-target", banner: "自定义 target：来自项目 .cargo/config.toml 的 build.target-dir / CARGO_TARGET_DIR（cargo metadata 已识别）", rows: [
        row("ct-inc-d", "debug/incremental", "incremental", "debug", 300, "cleanable", "debug 增量缓存", "位于自定义 target 目录", { light: true, standard: true, full: true }),
        row("ct-inc-r", "release/incremental", "incremental", "release", 110, "cleanable", "release 增量缓存", "", { light: true, standard: true, full: true }),
        row("ct-fp", "debug/.fingerprint", "fingerprint", "debug", 22, "cleanable", "旧指纹", "", { standard: true, full: true }),
        row("ct-deps", "debug/deps（14 天前）", "deps", "debug", 360, "cleanable", "旧依赖产物", "", { standard: true, full: true }),
      ] }),
      "builddir-custom": mk("builddir-custom", "自定义 build-dir（builddir-demo）", { projectId: "p-builddir-demo", projectName: "builddir-demo", projectPath: "~/Develop/builddir-demo", targetDir: "~/Develop/builddir-demo/target", buildDir: "~/Develop/builddir-demo/build", buildDirNote: "build_directory 与 target 不同（build.build-dir 已配置）", targetKind: "custom-builddir", banner: "自定义 build-dir：中间产物在 build/，最终产物在 target/（cargo metadata 的 build_directory 字段已识别）", rows: [
        row("bd-inc-d", "build/debug/incremental", "incremental", "debug", 210, "cleanable", "debug 增量缓存（位于 build-dir）", "build-dir 中的中间产物", { light: true, standard: true, full: true }),
        row("bd-inc-r", "build/release/incremental", "incremental", "release", 70, "cleanable", "release 增量缓存", "", { light: true, standard: true, full: true }),
        row("bd-fp", "build/debug/.fingerprint", "fingerprint", "debug", 18, "cleanable", "旧指纹", "", { standard: true, full: true }),
        row("bd-build", "build/debug/build", "build", "debug", 84, "cleanable", "构建脚本输出", "", { standard: true, full: true }),
        row("bd-deps", "build/debug/deps（14 天前）", "deps", "debug", 240, "cleanable", "旧依赖产物", "", { standard: true, full: true }),
        row("bd-bin", "target/debug/builddir-demo", "binary", "debug", 11, "protected", "最终二进制（位于 target/）· 默认保护", "", {}),
      ] }),
      "tiny-keep-binary": mk("tiny-keep-binary", "保留候选二进制（tiny-cli）", { projectId: "p-tiny-cli", projectName: "tiny-cli", projectPath: "~/Develop/tiny-cli", rows: [
        row("tk-inc-d", "target/debug/incremental", "incremental", "debug", 84, "cleanable", "debug 增量缓存", "", { light: true, standard: true, full: true }),
        row("tk-inc-r", "target/release/incremental", "incremental", "release", 26, "cleanable", "release 增量缓存", "", { light: true, standard: true, full: true }),
        row("tk-bin-r", "target/release/tiny-cli（候选版本 v1.2.0-rc1）", "binary", "release", 18, "protected", "独立候选二进制 · 默认保护（请勿清理）", "手动复制到 target 的候选版本；不属于可自动清理产物", {}),
        row("tk-fp", "target/debug/.fingerprint", "fingerprint", "debug", 12, "cleanable", "旧指纹", "", { standard: true, full: true }),
      ], banner: "检测到用户保留的候选二进制：target/release/tiny-cli（受保护，不会清理）" }),
      "shared-target": mk("shared-target", "共享 target 目录（shared-target-lab）", { projectId: "p-shared-target-lab", projectName: "shared-target-lab", projectPath: "~/Develop/shared-target-lab", targetDir: "~/Develop/.shared-cargo-target", buildDir: "~/Develop/.shared-cargo-target", buildDirNote: "共享构建目录：3 个项目引用同一路径", targetKind: "shared-target", shared: true, sharedText: "该构建目录由 3 个项目共享（shared-target-lab、tiny-cli、builddir-demo 的自定义配置）→ 默认保护，不自动清理", banner: "共享构建目录由多个项目共用，默认保护", rows: [
        row("st-inc-d", "debug/incremental", "incremental", "debug", 580, "protected", "共享目录增量缓存 · 受保护（共享目标）", "其他项目也可能依赖此构建目录", {}),
        row("st-deps", "debug/deps", "deps", "debug", 820, "protected", "共享目录依赖产物 · 受保护", "", {}),
        row("st-fp", "debug/.fingerprint", "fingerprint", "debug", 64, "protected", "共享目录指纹 · 受保护", "", {}),
      ] }),
      "unknown-state": mk("unknown-state", "构建状态未知（unknown-state-demo）", { projectId: "p-unknown-state-demo", projectName: "unknown-state-demo", projectPath: "~/work/unknown-state-demo", buildState: "unknown", buildStateText: "无法确认构建状态", lockText: "未找到可判定的构建锁；不能确认是否正在编译 → 保守处理，暂不清理", banner: "无法确认构建状态，保守处理：本次不提供清理", rows: [
        row("us-inc-d", "target/debug/incremental", "incremental", "debug", 420, "blocked", "构建状态未知 · 暂不清理", "无法确认是否有构建进程正在使用", {}),
        row("us-inc-r", "target/release/incremental", "incremental", "release", 80, "blocked", "构建状态未知 · 暂不清理", "", {}),
        row("us-deps", "target/debug/deps", "deps", "debug", 120, "stat", "仅统计", "", { standard: true, full: true }),
      ] }),
      "building-state": mk("building-state", "正在编译（codeleveler）", { projectId: "p-codeleveler", projectName: "codeleveler", projectPath: "~/Develop/codeleveler", buildState: "building", buildStateText: "正在编译", lockText: "检测到 Cargo 正在构建（构建锁被持有）", banner: "项目正在编译，暂时无法清理（当前 profile 的构建锁被持有）", rows: [
        row("bdg-inc-d", "target/debug/incremental", "incremental", "debug", 1400, "blocked", "正在编译 · 暂不清理", "构建锁被持有（.cargo-lock）", {}),
        row("bdg-inc-r", "target/release/incremental", "incremental", "release", 520, "blocked", "正在编译 · 暂不清理", "", {}),
        row("bdg-deps", "target/debug/deps", "deps", "debug", 1600, "stat", "仅统计", "", { standard: true, full: true }),
      ] }),
      "all-protected": mk("all-protected", "全部受保护（client-secret-project）", { projectId: "p-client-secret-project", projectName: "client-secret-project", projectPath: "~/work/client-secret-project", banner: "该项目在保护规则中（用户保护项目），构建产物不会被清理", rows: [
        row("ap-inc", "target/debug/incremental", "incremental", "debug", 450, "protected", "项目受保护 · 不参与清理", "设置 › 保护规则", {}),
        row("ap-fp", "target/debug/.fingerprint", "fingerprint", "debug", 30, "protected", "项目受保护", "", {}),
        row("ap-bin", "target/release/client-tool", "binary", "release", 16, "protected", "最终二进制 · 默认保护", "", {}),
      ] }),
      "empty-target": mk("empty-target", "无可清理内容（clean-demo）", { projectId: "p-clean-demo", projectName: "clean-demo", projectPath: "~/work/clean-demo", rows: [],
        banner: "在该项目中未发现构建产物（Go 项目无项目内构建缓存；全局缓存见后续阶段）" }),
      "unknown-files": mk("unknown-files", "含未知文件（muxlayer-core 附加样本）", { projectId: "p-muxlayer-core", projectName: "muxlayer-core", projectPath: "~/Develop/apps/muxlayer-core", rows: muxRows.concat([
        row("uf-qa", "target/debug/qa-artifacts/", "unknown", "debug", 420, "protected", "无法识别的目录（非 Cargo 产物）· 默认保护", "不在 Cargo 生成物白名单内：target/debug/qa-artifacts/", {}),
        row("uf-build-extra", "target/release/bench-results.json", "unknown", "release", 6, "protected", "无法识别的文件 · 默认保护", "不在 Cargo 生成物白名单内", {}),
      ]), banner: "发现无法识别的用户文件（target/debug/qa-artifacts/ 等）→ 默认保护，不清理" }),
    };
  }
  const RUST_SCENARIO_ORDER = ["muxlayer-normal", "codeleveler-workspace", "agentgate-multi-profile", "meshvia-custom-target", "builddir-custom", "tiny-keep-binary", "shared-target", "unknown-state", "building-state", "all-protected", "unknown-files", "empty-target"];

  // ───────────────────────── 磁盘分析树 ─────────────────────────
  const DISK_TREE = {
    name: "Macintosh HD", kind: "root", children: [
      { name: "Users", kind: "group", children: [
        { name: "mengmian", kind: "group", children: [
          { name: "Library", kind: "group", children: [
            { name: "Application Support", kind: "app", children: [{ name: "Docker", size: 3600, kind: "app" }, { name: "MobileSync", size: 2800, kind: "app" }, { name: "Slackly", size: 1900, kind: "app" }, { name: "其他", size: 2100, kind: "app" }] },
            { name: "Containers", kind: "app", children: [{ name: "com.apple.Safari", size: 2100, kind: "app", protected: true }, { name: "其他容器", size: 6900, kind: "app" }] },
            { name: "Caches", kind: "cache", children: [{ name: "Google", size: 1800, kind: "cache" }, { name: "com.example.studio", size: 1240, kind: "cache" }, { name: "Homebrew", size: 900, kind: "cache" }, { name: "其他缓存", size: 1400, kind: "cache" }] },
            { name: "Mobile Documents（iCloud）", size: 6200, kind: "personal", protected: true },
            { name: "Developer", size: 4800, kind: "dev" },
            { name: "其他", size: 3400, kind: "other" },
          ] },
          { name: "Develop", kind: "dev", children: [{ name: "apps/muxlayer-core", size: 3470, kind: "dev" }, { name: "CodeLeveler", size: 6620, kind: "dev" }, { name: "shared-target-lab", size: 1920, kind: "dev" }, { name: "其他项目", size: 3200, kind: "dev" }] },
          { name: "work", kind: "dev", children: [{ name: "meshvia-node", size: 1395, kind: "dev" }, { name: "agentgate-proxy", size: 1610, kind: "dev" }, { name: "notes-sync", size: 2500, kind: "dev" }, { name: "其他", size: 1400, kind: "dev" }] },
          { name: "Downloads", kind: "personal", children: [{ name: "Xcode_27_beta.dmg", size: 8420, kind: "personal" }, { name: "其他下载", size: 2100, kind: "personal" }] },
          { name: "Documents", size: 4100, kind: "personal" },
          { name: "Movies", size: 3200, kind: "personal" },
          { name: "Pictures", size: 12400, kind: "personal" },
          { name: ".cache", size: 2150, kind: "cache" },
          { name: "无法访问的目录", size: null, kind: "unreachable" },
        ] },
        { name: "Shared", size: 5600, kind: "group" },
      ] },
      { name: "Applications", kind: "app", children: [{ name: "DevBox.app", size: 1180, kind: "app" }, { name: "Docker Desktop.app", size: 1840, kind: "app" }, { name: "其他应用", size: 24200, kind: "app" }] },
      { name: "Library", kind: "system", children: [{ name: "Developer", size: 42100, kind: "dev" }, { name: "Application Support", size: 18600, kind: "system" }, { name: "Caches", size: 12200, kind: "cache" }, { name: "其他", size: 23300, kind: "other" }] },
      { name: "System", size: 18400, kind: "system", protected: true },
      { name: "private", size: 10200, kind: "system" },
      { name: "opt", size: 8100, kind: "system" },
    ],
  };
  function computeTree(node) {
    if (node.children) { node.children.forEach(computeTree); node.size = node.children.reduce((n, c) => n + (c.size || 0), 0); }
    return node;
  }
  computeTree(DISK_TREE);
  const DISK_KINDS = { cache: { label: "缓存", cls: "c1" }, dev: { label: "开发", cls: "c2" }, app: { label: "应用", cls: "c3" }, personal: { label: "个人文件", cls: "c4" }, system: { label: "系统", cls: "c5" }, other: { label: "其他", cls: "c5" }, group: { label: "目录", cls: "c3" }, unreachable: { label: "无法访问", cls: "c5" } };

  const LARGE_FILES = [
    { id: "lf1", name: "Docker.raw", path: "~/Library/Application Support/Docker/Docker.raw", sizeGb: 12.6, time: "今天 14:02", kind: "虚拟机磁盘", tag: "应用数据 · 已保护", tone: "bad", protect: true, note: "虚拟磁盘数据，可能包含容器与数据卷" },
    { id: "lf2", name: "Xcode_27_beta.dmg", path: "~/Downloads/Xcode_27_beta.dmg", sizeGb: 8.42, time: "2026-11-02", kind: "安装包", tag: "旧安装包", tone: "warn", note: "旧安装包不等于垃圾，默认不选" },
    { id: "lf3", name: "screen-record-2026-12-01.mov", path: "~/Movies/screen-record-2026-12-01.mov", sizeGb: 3.18, time: "2026-12-01", kind: "视频", tag: "个人文件", tone: "warn", note: "个人录屏，默认不选" },
    { id: "lf4", name: "events-2026-11.parquet", path: "~/work/dataset/events-2026-11.parquet", sizeGb: 1.94, time: "2026-11-30", kind: "数据文件", tag: "工作数据", tone: "warn", note: "工作数据，默认不选" },
    { id: "lf5", name: "muxlayer-2.0.22-aarch64.dmg", path: "~/Develop/muxlayer-qa/artifacts/muxlayer-2.0.22-aarch64.dmg", sizeGb: 0.412, time: "2026-12-28", kind: "构建产物", tag: "候选版本 · 保留", tone: "neutral", protect: true, note: "候选发布版本，受保护" },
    { id: "lf6", name: "Archive-2024-backup.zip", path: "~/Downloads/Archive-2024-backup.zip", sizeGb: 1.28, time: "2026-10-15", kind: "压缩包", tag: "个人文件", tone: "warn", note: "压缩包可能包含个人资料，默认不选" },
    { id: "lf7", name: "cloud-placeholder.mov", path: "~/Library/Mobile Documents/com~apple~CloudDocs/cloud-placeholder.mov", sizeGb: 2.2, time: "未下载", kind: "云同步占位", tag: "云同步 · 已保护", tone: "bad", protect: true, note: "iCloud 占位文件，不读取、不删除" },
  ].map((f) => Object.assign(f, { size: Math.round(f.sizeGb * GB), protected: !!f.protect }));

  const DUP_GROUPS = [
    { id: "g1", title: "keynote-intro.mov", size: mb(842), kind: "regular", copies: [
      { id: "g1a", path: "~/Movies/keynote-intro.mov", time: "2026-11-18", note: "" },
      { id: "g1b", path: "~/Downloads/keynote-intro.mov", time: "2026-10-02", note: "" },
      { id: "g1c", path: "~/Desktop/keynote-intro.mov", time: "2026-11-18", note: "" },
      { id: "g1d", path: "~/work/backup/keynote-intro.mov", time: "2026-09-30", note: "" },
    ], note: "4 份内容相同（完整摘要一致）；APFS 克隆可能使实际释放少于估算" },
    { id: "g2", title: "logo-final-v7.png（不同文件名，内容相同）", size: mb(12), kind: "regular", copies: [
      { id: "g2a", path: "~/Develop/brand/logo-final-v7.png", time: "2026-08-01", note: "" },
      { id: "g2b", path: "~/Downloads/logo-final-FINAL.png", time: "2026-08-03", note: "" },
      { id: "g2c", path: "~/work/site/assets/brand-logo-export.png", time: "2026-08-05", note: "" },
    ], note: "3 份内容相同；APFS 克隆可能使实际释放少于估算" },
    { id: "g3", title: "archive-2024.zip", size: mb(1310), kind: "regular", copies: [
      { id: "g3a", path: "~/work/backup/archive-2024.zip", time: "2026-01-10", note: "" },
      { id: "g3b", path: "~/Library/Mobile Documents/com~apple~CloudDocs/archive-2024.zip", time: "2026-01-11", note: "iCloud 云同步 · 受保护，不参与删除", protected: true },
    ], note: "其中 1 份位于 iCloud（受保护）；可清理副本仅 1 份" },
    { id: "g4", title: "dataset-2025.parquet（硬链接）", size: mb(640), kind: "hardlink", copies: [
      { id: "g4a", path: "~/work/dataset/dataset-2025.parquet", time: "2026-03-02", note: "与下一路径为同一文件（硬链接）" },
      { id: "g4b", path: "~/work/backup/dataset-2025.parquet", time: "2026-03-02", note: "与上一路径为同一文件（硬链接）" },
    ], note: "硬链接不是重复文件：删除任一路径不释放空间，不计入可释放估算（已排除）", hardlink: true },
  ];

  // ───────────────────────── 历史 / 隔离区初始 ─────────────────────────
  function defaultHistory() {
    return [
      { id: "h-1", time: "2026-12-28 14:32", kind: "智能清理", scope: "smart", items: 2, freed: mb(1480), quarantined: 0, status: "完成", statusTone: "live", detail: "规则集 r0.1 · 已确认归属的缓存与日志（直接删除）；无隔离项", outcomes: [{ name: "应用缓存（未运行的应用）", state: "成功", note: "已直接删除", size: mb(1270), freed: mb(1270) }, { name: "已确认归属的过期日志", state: "成功", note: "已直接删除", size: mb(215), freed: mb(215) }] },
      { id: "h-2", time: "2026-12-26 10:15", kind: "开发清理 · Rust 增量缓存", scope: "rust", items: 2, freed: mb(520), quarantined: 0, status: "部分完成", statusTone: "warn", detail: "muxlayer-core · 1 项成功，1 项复核时发现状态变化已跳过", outcomes: [{ name: "target/debug/incremental", state: "成功", note: "已直接删除", size: mb(520), freed: mb(520) }, { name: "target/release/incremental", state: "跳过", note: "复核时发现最近有构建活动（已跳过）", size: mb(110), freed: 0 }] },
      { id: "h-3", time: "2026-12-24 18:02", kind: "应用卸载 · Example Studio", scope: "app", items: 4, freed: 0, quarantined: mb(284), status: "完成", statusTone: "live", detail: "移入隔离区 284 MB（未释放空间）；个人数据与偏好未勾选；无系统级组件", outcomes: [{ name: "Example Studio.app", state: "成功", note: "已移入隔离区", size: mb(208), freed: 0 }, { name: "缓存与日志", state: "成功", note: "已移入隔离区", size: mb(76), freed: 0 }] },
      { id: "h-4", time: "2026-12-20 09:41", kind: "清空隔离区", scope: "purge", items: 12, freed: mb(3120), quarantined: 0, status: "完成", statusTone: "live", detail: "永久删除隔离区 12 项，实际释放 3.12 GB", outcomes: [] },
      { id: "h-5", time: "2026-12-18 21:10", kind: "智能清理", scope: "smart", items: 0, freed: 0, quarantined: 0, status: "已取消", statusTone: "neutral", detail: "扫描阶段由用户取消，未执行任何清理", outcomes: [] },
    ];
  }
  function defaultQuarantine() {
    return [
      { id: "q-1", name: "Example Studio.app", orig: "/Applications/Example Studio.app", size: mb(208), time: "2026-12-24 18:02", kind: "应用本体", state: "quarantined", expires: null, conflict: false },
      { id: "q-2", name: "com.example.studio", orig: "~/Library/Caches/com.example.studio", size: mb(64), time: "2026-12-24 18:02", kind: "应用缓存", state: "quarantined", expires: null, conflict: false },
      { id: "q-3", name: "com.example.studio", orig: "~/Library/Logs/com.example.studio", size: mb(12), time: "2026-12-24 18:02", kind: "应用日志", state: "quarantined", expires: null, conflict: false },
      { id: "q-4", name: "OldSync", orig: "~/Library/Application Support/OldSync", size: mb(12), time: "2026-12-23 11:20", kind: "疑似残留（启发式）", state: "quarantined", expires: null, conflict: true, conflictNote: "原路径已被重新创建的文件占用 → 恢复时会产生冲突，不会覆盖现有文件" },
      { id: "q-5", name: "archive-2024.zip", orig: "~/work/backup/archive-2024.zip", size: mb(1310), time: "2026-12-22 09:05", kind: "重复文件副本", state: "quarantined", expires: null, conflict: false },
    ];
  }

  function build(scale) {
    const s = scale || "default";
    let projects;
    if (s === "100") projects = genProjects(100);
    else if (s === "500") projects = genProjects(500);
    else projects = finalizeProjects(defaultProjects());
    // default projects mapping to rust scenarios
    projects.forEach((p) => { if (!p.generated) p.rustScenario = scenarioFor(p.id); });
    let worktrees = defaultWorktrees();
    if (s === "100wt") worktrees = genWorktrees(100);
    let apps = defaultApps();
    if (s === "300") apps = genApps(300);
    const rustScenarios = defaultRustScenarios();
    // 让同一项目的构建产物/可清理值与 Rust 详情场景严格一致
    projects.forEach((p) => {
      if (p.generated) return;
      const sc = p.rustScenario && rustScenarios[p.rustScenario];
      if (!sc) return;
      p.components.build = sc.rows.reduce((n, r) => n + r.size, 0);
      p.cleanable = sc.rows.filter((r) => r.status === "cleanable" && r.flags.light).reduce((n, r) => n + r.size, 0);
      p.total = p.components.source + p.components.build + p.components.deps + p.components.other;
      p.reclaimable = p.status === "protected" ? 0 : p.cleanable;
      p.eligible = p.cleanable > 0 && p.status !== "protected" && p.status !== "building" && p.status !== "unknown" && p.status !== "clean";
      p.r1Eligible = p.eligible && p.eco === "Rust";
    });
    // 磁盘分析树：叶子示意值单位为 MB，转换为字节；再与项目列表对应目录对齐
    const diskTree = JSON.parse(JSON.stringify(DISK_TREE));
    (function scale(node) {
      if (node.children) node.children.forEach(scale);
      else if (typeof node.size === "number") node.size = node.size * MB;
    })(diskTree);
    computeTree(diskTree);
    const byName = {};
    projects.forEach((p) => { if (!p.generated) byName[p.name] = p.total; });
    const byRepo = {};
    Object.keys(byName).forEach((k) => { /* noop */ });
    (function sync(node) {
      if (!node.children) return;
      node.children.forEach((c) => {
        if (c.name === "apps/muxlayer-core" && byName["muxlayer-core"]) c.size = byName["muxlayer-core"];
        if (c.name === "CodeLeveler" && byName["codeleveler"]) c.size = byName["codeleveler"];
        if (c.name === "shared-target-lab" && byName["shared-target-lab"]) c.size = byName["shared-target-lab"];
        if (c.name === "meshvia-node" && byName["meshvia-node"]) c.size = byName["meshvia-node"];
        if (c.name === "agentgate-proxy" && byName["agentgate-proxy"]) c.size = byName["agentgate-proxy"];
        if (c.name === "notes-sync" && byName["notes-sync"]) c.size = byName["notes-sync"];
      });
      computeTree(node);
    })(diskTree);
    const usedGb = Math.round((diskTree.size / GB) * 10) / 10;
    const volume = { name: "Macintosh HD", totalGb: 994.7, usedGb, freeGb: Math.round((994.7 - usedGb) * 10) / 10 };
    return {
      scale: s,
      projects, worktrees, apps, leftovers: LEFTOVERS.map((l) => JSON.parse(JSON.stringify(l))),
      rustScenarios, rustScenarioOrder: RUST_SCENARIO_ORDER,
      smartItems: SMART_ITEMS.map((x) => Object.assign({}, x)), smartScanMeta: SMART_SCAN_META,
      diskTree, diskKinds: DISK_KINDS,
      largeFiles: LARGE_FILES.map((x) => Object.assign({}, x)),
      dupGroups: JSON.parse(JSON.stringify(DUP_GROUPS)),
      history: defaultHistory(), quarantine: defaultQuarantine(),
      volume,
      devRootPresets: ["~/code", "~/src", "~/Projects", "~/workspace"],
      protections: [
        { id: "builtin-docs", kind: "内置", value: "~/Documents、~/Desktop、~/Pictures", note: "个人文档与照片图库", builtin: true },
        { id: "builtin-keys", kind: "内置", value: "**/.env、**/.env.*、**/*.pem、**/*.key、~/.ssh、`~/.gnupg`、Keychain", note: "密钥与凭据 · 永久保护，不移动/不删除", builtin: true },
        { id: "builtin-agent", kind: "内置", value: "~/.claude、~/.codex、~/.cursor、~/.muxlayer、**/CLAUDE.md、**/AGENTS.md", note: "AI Agent 会话、记忆与配置 · 第一版不清理", builtin: true },
        { id: "builtin-sys", kind: "内置", value: "/System、/Library/LaunchDaemons、/Library/PrivilegedHelperTools", note: "系统关键目录（需要管理员权限项只读展示并跳过）", builtin: true },
        { id: "user-1", kind: "路径", value: "~/work/client-secret-project", note: "项目保护", builtin: false },
        { id: "user-2", kind: "路径", value: "~/Develop/AgentGate/docs", note: "用户保护目录", builtin: false },
        { id: "user-3", kind: "模式", value: "**/release-key.*", note: "发布密钥", builtin: false },
      ],
      settings: { keepDays: 7, autoPurgeDays: 0, includeHidden: true, scanConcurrency: 2, lastScanAt: null, lastCleanupAt: "2026-12-28 14:32" },
      demo: "normal",
    };
  }

  window.CD = { MB, GB, mb, build, activityLabel, finalizeWorktree, finalizeApp, finalizeProjects };
})();