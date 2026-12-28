/* MuxLayer Cleanup Center R0.1 原型状态模型与统一选择/计划语义（示意，仅在内存中运行） */
(function () {
  "use strict";
  const { MB, GB, mb } = window.CD;
  const sum = (arr, f) => (arr || []).reduce((n, x) => n + (f ? f(x) : x), 0);
  const esc = (s) => String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const fmt = (b) => {
    if (b == null) return "—";
    const a = Math.abs(b);
    if (a >= GB) return (b / GB).toFixed(2) + " GB";
    if (a >= MB) return (b / MB).toFixed(b / MB >= 100 ? 0 : 1) + " MB";
    if (a >= 1024) return Math.round(b / 1024) + " KB";
    return Math.round(b) + " B";
  };
  const fmtSigned = (b) => (b == null ? "—" : (b >= 0 ? "+" : "") + fmt(b));
  const pct = (a, b) => (b > 0 ? Math.round((a / b) * 100) : 0);
  const uid = (() => { let n = 0; return (p) => (p || "id") + "-" + (++n); })();
  const now = () => { const d = new Date(); const p = (x) => String(x).padStart(2, "0"); return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`; };
  const clone = (x) => JSON.parse(JSON.stringify(x));

  const state = { initialized: false };
  function freshTransient() {
    state.sel = {
      smart: {}, dev: {}, rust: {}, wt: {}, appsBatch: {}, appsBatchOrder: [], leftover: {}, leftoverApp: {}, large: {}, dupSel: {}, dupKeep: {},
      appItems: {}, appMode: {},
    };
    state.ui = {
      projectSel: null, projectScroll: 0,
      rustScenario: "muxlayer-normal", rustMode: "light",
      wtSel: null, wtCollapsed: {}, wtSort: "size", wtStatus: "all", wtQ: "",
      appSel: null, appTab: "installed",
      diskPath: [], diskKind: "all", diskView: "treemap",
      largeSort: "size", largeMin: 0, largeType: "all",
      historySel: null, settingsTab: "protection",
      smartScan: { phase: "idle", entries: 0, candidates: 0, denied: 0, phaseText: "", startedAt: 0 },
      devScanning: false, devScanAt: null,
      drawer: null, dialog: null, dialogData: null,
    };
    state.filters = {
      dev: { q: "", eco: "all", status: "all", sort: "cleanable", onlyCleanable: false, onlyProtected: false },
      wt: { q: "", status: "all", sort: "size" },
      apps: { q: "", sort: "size", type: "all", tab: "installed", batchMode: false },
      history: { kind: "all" },
      large: { type: "all", sort: "size" },
    };
    state.plan = null;
    state.result = null;
    state.lastDup = {};
  }
  function init(protoMode) {
    state.protoMode = protoMode === "r1" ? "r1" : "full";
    state.dataScale = "default";
    state.theme = "light";
    state.demo = "normal";
    state.route = state.protoMode === "r1" ? "/dev" : "/smart";
    state.data = window.CD.build("default");
    state.smartInit = clone(state.data.smartItems);
    freshTransient();
    state.settings = { keepDays: 7, autoPurgeDays: 0, includeHidden: true, scanConcurrency: 2, lastScanAt: null, lastCleanupAt: state.data.settings.lastCleanupAt, devRoots: ["~/Develop", "~/work"], excludedPaths: [] };
    state.initialized = true;
  }
  function resetAll(scale) {
    const mode = state.protoMode, theme = state.theme;
    const route = state.route;
    state.dataScale = scale || state.dataScale;
    state.data = window.CD.build(state.dataScale);
    state.smartInit = clone(state.data.smartItems);
    state.protoMode = mode; state.theme = theme; state.route = route; state.demo = "normal";
    state.settings = { keepDays: 7, autoPurgeDays: 0, includeHidden: true, scanConcurrency: 2, lastScanAt: null, lastCleanupAt: state.data.settings.lastCleanupAt, devRoots: ["~/Develop", "~/work"], excludedPaths: [] };
    freshTransient();
    // 若当前路由在新模式下不可用，回到默认
    if (!routeAllowed(route, mode)) state.route = mode === "r1" ? "/dev" : "/smart";
  }
  function routeAllowed(route, mode) {
    if (mode !== "r1") return true;
    if (route === "/result") return true;
    return ["/dev", "/dev/rust", "/dev/worktrees", "/disk-basic", "/history", "/settings"].includes(route);
  }
  // ───────────────────────── Smart cleanup ─────────────────────────
  function smartVisibleGroups() {
    const items = state.smartInit;
    if (state.demo === "empty") {
      return [
        { id: "recommended", title: "推荐清理", hint: "可自动重建、低风险", tone: "live", items: [] },
        { id: "review", title: "需要确认", hint: "需重新下载或存在不确定性", tone: "warn", items: [] },
        { id: "protected", title: "受保护", hint: "永久保护，不参与清理", tone: "neutral", items: items.filter((i) => i.group === "protected") },
      ];
    }
    const groups = [
      { id: "recommended", title: "推荐清理", hint: "可自动重建、来源已确认", tone: "live" },
      { id: "review", title: "需要确认", hint: "需要你逐项确认", tone: "warn" },
      { id: "protected", title: "受保护", hint: "永久保护或包含用户数据，不参与清理（只读）", tone: "neutral" },
    ];
    if (state.demo === "permission") groups.push({ id: "unreachable", title: "无法访问", hint: "权限不足，未计入容量；可在系统设置中手动授权", tone: "warn" });
    return groups.map((g) => Object.assign({}, g, { items: items.filter((i) => i.group === g.id && !i.cleaned) }));
  }
  function smartEligible(it) { return it && it.selectable && (it.group === "recommended" || it.group === "review") && !it.cleaned; }
  function smartDefaultSelection() { const s = {}; state.smartInit.forEach((it) => { if (smartEligible(it) && it.default) s[it.id] = true; }); return s; }
  function smartSelStats() {
    const all = state.smartInit.filter((i) => !i.cleaned && ["recommended", "review"].includes(i.group));
    const sel = all.filter((i) => smartEligible(i) && state.sel.smart[i.id]);
    return {
      selected: sel, count: sel.length,
      deleteBytes: sum(sel.filter((i) => i.action === "delete"), (i) => i.size),
      quarBytes: sum(sel.filter((i) => i.action === "quarantine"), (i) => i.size),
      trashBytes: sum(sel.filter((i) => i.action === "trash"), (i) => i.size),
      selectableCount: all.filter(smartEligible).length,
    };
  }
  function smartPlanItems() {
    return smartSelStats().selected.map((it) => ({ key: "smart:" + it.id, id: it.id, name: it.name, path: it.path, size: it.size, action: it.action, meta: { smartId: it.id } }));
  }

  // ───────────────────────── Developer projects ─────────────────────────
  function devRootProjects() {
    const roots = state.settings.devRoots;
    const excl = state.settings.excludedPaths || [];
    return state.data.projects.filter((p) => {
      if (p.cleaned && p.cleanable === 0 && p.hiddenAfterClean) return true; // still listed
      if (!roots.some((r) => p.path.startsWith(r))) return false;
      if (excl.some((e) => p.path === e || p.path.startsWith(e + "/"))) return false;
      return true;
    });
  }
  const STATUS_LABEL = { active: "使用中", idle: "空闲", building: "正在构建", protected: "受保护", clean: "无可清理项", unknown: "状态未知" };
  function devEligible(p) { return state.protoMode === "r1" ? p.r1Eligible : p.eligible; }
  function devFilteredProjects() {
    const f = state.filters.dev;
    let list = devRootProjects();
    if (f.q) { const q = f.q.toLowerCase(); list = list.filter((p) => p.name.toLowerCase().includes(q) || p.path.toLowerCase().includes(q) || p.repo.toLowerCase().includes(q)); }
    if (f.eco !== "all") list = list.filter((p) => p.eco === f.eco);
    if (f.status !== "all") list = list.filter((p) => p.status === f.status);
    if (f.onlyCleanable) list = list.filter((p) => devEligible(p));
    if (f.onlyProtected) list = list.filter((p) => p.protected);
    const sorts = {
      cleanable: (a, b) => (b.cleanable || 0) - (a.cleanable || 0) || b.total - a.total,
      total: (a, b) => b.total - a.total,
      build: (a, b) => b.components.build - a.components.build,
      activity: (a, b) => a.activityDays - b.activityDays,
      name: (a, b) => a.name.localeCompare(b.name),
    };
    return list.slice().sort(sorts[f.sort] || sorts.cleanable);
  }
  function devSelAllEligible() { return state.data.projects.filter((p) => devRootProjects().includes(p) && devEligible(p) && state.sel.dev[p.id]).map((p) => p.id); }
  function devStats() {
    const allSelected = devRootProjects().filter((p) => devEligible(p) && state.sel.dev[p.id]);
    const visible = devFilteredProjects();
    const visibleIds = new Set(visible.map((p) => p.id));
    const hidden = allSelected.filter((p) => !visibleIds.has(p.id));
    const visibleSelectable = visible.filter(devEligible);
    return {
      selected: allSelected, count: allSelected.length,
      hiddenCount: hidden.length, hiddenBytes: sum(hidden, (p) => p.cleanable),
      visibleSelectableCount: visibleSelectable.length,
      cleanItemCount: allSelected.length,
      bytes: sum(allSelected, (p) => p.cleanable),
      blockedVisible: visible.filter((p) => (p.cleanable > 0 || p.status === "protected" || p.status === "building") && !devEligible(p)).length,
      allVisibleSelected: visibleSelectable.length > 0 && visibleSelectable.every((p) => state.sel.dev[p.id]),
      someVisibleSelected: visibleSelectable.some((p) => state.sel.dev[p.id]),
    };
  }
  function devPlanItems() {
    return devRootProjects().filter((p) => devEligible(p) && state.sel.dev[p.id]).map((p) => ({ key: "dev:" + p.id, id: p.id, name: p.name, path: p.path, size: p.cleanable, action: "delete", meta: { projectId: p.id, label: p.cleanLabel, eco: p.eco } }));
  }

  // ───────────────────────── Rust scenarios ─────────────────────────
  function rustScenario() { const k = state.ui.rustScenario; return state.data.rustScenarios[k] || state.data.rustScenarios[state.data.rustScenarioOrder[0]]; }
  function rustMode() { return state.protoMode === "r1" ? "light" : state.ui.rustMode; }
  function rustRowInfo(row, mode, scenario) {
    if (row.status === "cleaned") return { selectable: false, label: "已清理", key: "cleaned" };
    if (row.status === "protected") return { selectable: false, label: "受保护", key: "protected" };
    if (row.status === "blocked") return { selectable: false, label: "暂时无法清理", key: "blocked" };
    if (scenario && scenario.shared) return { selectable: false, label: "受保护（共享构建目录）", key: "protected" };
    if (row.status === "stat") return { selectable: false, label: "仅统计", key: "stat" };
    const can = mode === "custom" ? !!(row.flags.full || row.flags.standard || row.flags.light) : !!row.flags[mode];
    if (!can) return { selectable: false, label: state.protoMode === "r1" && row.category !== "incremental" ? "仅统计 · 后续阶段支持" : "仅统计", key: "stat" };
    return { selectable: true, label: "可清理", key: "cleanable" };
  }
  function rustSelectableRows(mode, scenario) { mode = mode || rustMode(); scenario = scenario || rustScenario(); return scenario.rows.filter((r) => rustRowInfo(r, mode, scenario).selectable); }
  function rustDefaultSelection(mode, scenario) {
    if (mode === "custom") return {};
    const s = {}; rustSelectableRows(mode, scenario).forEach((r) => { s[r.id] = true; }); return s;
  }
  function rustResetSelection(mode) { mode = mode || rustMode(); state.sel.rust = rustDefaultSelection(mode, rustScenario()); }
  function rustSelStats() {
    const mode = rustMode(), sc = rustScenario();
    const sel = sc.rows.filter((r) => state.sel.rust[r.id] && rustRowInfo(r, mode, sc).selectable);
    const selectable = rustSelectableRows(mode, sc);
    return { rows: sel, count: sel.length, bytes: sum(sel, (r) => r.size), selectableCount: selectable.length, allSelected: selectable.length > 0 && selectable.every((r) => state.sel.rust[r.id]), someSelected: selectable.some((r) => state.sel.rust[r.id]) };
  }
  function rustPlanItems() {
    const mode = rustMode(), sc = rustScenario();
    const sel = sc.rows.filter((r) => state.sel.rust[r.id] && rustRowInfo(r, mode, sc).selectable);
    return sel.map((r) => ({ key: "rust:" + r.id, id: r.id, name: r.dir, path: sc.targetDir + "/" + r.dir.replace(/^target\//, ""), size: r.size, action: "delete", meta: { rustRowId: r.id, scenarioKey: state.ui.rustScenario, mode, category: r.category, profile: r.profile } }));
  }

  // ───────────────────────── Worktrees ─────────────────────────
  function wtActive() { return state.data.worktrees.filter((w) => !w.removed); }
  function wtRepos() { const seen = []; wtActive().forEach((w) => { if (!seen.includes(w.repo)) seen.push(w.repo); }); return seen; }
  function wtStatusGroup(w) {
    if (w.removable) return "removable";
    if (w.integration === "suspect" || w.integration === "unmerged") return "review";
    if (w.prunable) return "prunable";
    return "protected";
  }
  function wtRepoSummary(repo) {
    const list = wtActive().filter((w) => w.repo === repo);
    return {
      repo, count: list.length, total: sum(list, (w) => w.total),
      buildCleanable: sum(list, (w) => w.buildCleanable),
      removable: list.filter((w) => w.removable).length,
      review: list.filter((w) => wtStatusGroup(w) === "review").length,
      protectedCount: list.filter((w) => ["protected", "prunable"].includes(wtStatusGroup(w))).length,
      buildable: list.filter((w) => w.buildEligible).length,
    };
  }
  function wtVisible() {
    const f = state.filters.wt;
    const out = {};
    wtRepos().forEach((repo) => {
      let list = wtActive().filter((w) => w.repo === repo);
      if (f.q) { const q = f.q.toLowerCase(); list = list.filter((w) => (w.name + " " + w.branch + " " + w.repo + " " + w.path).toLowerCase().includes(q)); }
      if (f.status === "buildable") list = list.filter((w) => w.buildEligible);
      else if (f.status !== "all") list = list.filter((w) => wtStatusGroup(w) === f.status);
      const sorts = {
        size: (a, b) => b.total - a.total,
        build: (a, b) => b.build - a.build,
        activity: (a, b) => a.activityDays - b.activityDays,
        name: (a, b) => a.name.localeCompare(b.name),
      };
      out[repo] = list.slice().sort(sorts[f.sort] || sorts.size);
    });
    return out;
  }
  function wtSelStats() {
    const visibleRepos = wtVisible();
    const visibleIds = new Set(); Object.values(visibleRepos).forEach((arr) => arr.forEach((w) => visibleIds.add(w.id)));
    const selected = wtActive().filter((w) => w.buildEligible && state.sel.wt[w.id]);
    const hidden = selected.filter((w) => !visibleIds.has(w.id));
    const visibleEligible = Object.values(visibleRepos).flat().filter((w) => w.buildEligible);
    return {
      selected, count: selected.length, bytes: sum(selected, (w) => w.buildCleanable),
      hiddenCount: hidden.length, hiddenBytes: sum(hidden, (w) => w.buildCleanable),
      visibleEligible,
      allVisibleSelected: visibleEligible.length > 0 && visibleEligible.every((w) => state.sel.wt[w.id]),
      someVisibleSelected: visibleEligible.some((w) => state.sel.wt[w.id]),
    };
  }
  function wtPlanItems() {
    return wtActive().filter((w) => w.buildEligible && state.sel.wt[w.id]).map((w) => ({ key: "wt:" + w.id, id: w.id, name: w.name + " · " + (w.build ? fmt(w.build) : ""), path: w.path, size: w.buildCleanable, action: "delete", meta: { wtId: w.id, kind: "build" } }));
  }

  // ───────────────────────── Apps ─────────────────────────
  const appRank = (s) => {
    if (!s) return 999;
    if (/运行/.test(s)) return 0;
    if (/今天/.test(s)) return 1;
    if (/昨天/.test(s)) return 2;
    const m = /(\d+)\s*天前/.exec(s); if (m) return 2 + Number(m[1]);
    const mo = /(\d+)\s*个月前/.exec(s); if (mo) return 30 + Number(mo[1]) * 30;
    return 500;
  };
  function appsList(tab) {
    const f = state.filters.apps;
    let list = tab === "leftover" ? state.data.leftovers.slice() : state.data.apps.filter((a) => a.installed !== false);
    if (tab === "leftover") {
      if (f.q) { const q = f.q.toLowerCase(); list = list.filter((l) => l.name.toLowerCase().includes(q)); }
      return list;
    }
    if (f.q) { const q = f.q.toLowerCase(); list = list.filter((a) => (a.name + " " + a.dev + " " + a.path + " " + a.source).toLowerCase().includes(q)); }
    if (f.type !== "all") list = list.filter((a) => a.kind === f.type);
    const sorts = {
      size: (a, b) => b.total - a.total,
      name: (a, b) => a.name.localeCompare(b.name),
      recent: (a, b) => appRank(a.last) - appRank(b.last),
    };
    if (tab === "installed") return list.slice().sort(sorts[f.sort] || sorts.size);
    return list;
  }
  function appItemAllowed(app, item) {
    if (app.system || app.self || app.protected || app.running) return false;
    if (item.requiresAdmin || item.officialOnly || item.sharedKey || item.tier === "共享" || item.tier === "官方流程") return false;
    if (app.official && item.kind === "bundle") return false; // 官方卸载程序应用：应用本体需通过官方流程
    return true;
  }
  function appDefaultItem(app, item, mode) {
    if (!appItemAllowed(app, item)) return false;
    if (mode === "normal") return item.kind === "bundle";
    if (mode === "depth") return item.kind === "bundle" || ["cache", "logs", "http"].includes(item.kind);
    if (mode === "custom") return item.kind === "bundle";
    return false;
  }
  function appEnsure(app) {
    const id = app.id;
    if (!state.sel.appMode[id]) state.sel.appMode[id] = "normal";
    if (!state.sel.appItems[id]) {
      const m = {}; const mode = state.sel.appMode[id];
      app.sections.forEach((s) => s.items.forEach((it) => { m[it.id] = appDefaultItem(app, it, mode); }));
      state.sel.appItems[id] = m;
    }
  }
  function appMode(app) { appEnsure(app); return state.sel.appMode[app.id]; }
  function appSetMode(app, mode) {
    state.sel.appMode[app.id] = mode; const m = {};
    app.sections.forEach((s) => s.items.forEach((it) => { m[it.id] = appDefaultItem(app, it, mode); }));
    state.sel.appItems[app.id] = m;
  }
  function appSectionsView(app) {
    appEnsure(app); const sel = state.sel.appItems[app.id]; const mode = appMode(app);
    return app.sections.map((s) => ({
      id: s.id, title: s.title, hint: s.hint,
      items: s.items.map((it) => {
        const allowed = appItemAllowed(app, it);
        const checked = allowed && !!sel[it.id];
        let statusLabel = "";
        if (!allowed) statusLabel = app.running ? "应用正在运行 · 请先退出" : it.requiresAdmin ? "需要管理员权限 · 将跳过" : it.sharedKey ? "共享数据 · 禁止删除" : it.officialOnly ? "需官方流程" : (app.official && it.kind === "bundle") ? "请使用官方卸载程序" : (app.system || app.self || app.protected) ? "受保护 · 不可操作" : it.tier === "共享" ? "禁止删除" : "受保护";
        return Object.assign({}, it, { allowed, checked, statusLabel });
      }),
    }));
  }
  function appSelStats(app) {
    appEnsure(app); const sel = state.sel.appItems[app.id];
    const picked = [];
    app.sections.forEach((s) => s.items.forEach((it) => { if (appItemAllowed(app, it) && sel[it.id]) picked.push({ section: s.title, item: it }); }));
    return { items: picked, count: picked.length, countItems: picked.length, bytes: sum(picked, (x) => x.item.size), bundleSelected: picked.some((x) => x.item.kind === "bundle"), nonBundleCount: picked.filter((x) => x.item.kind !== "bundle").length, confirmedNotSelected: app.sections.flatMap((s) => s.items).filter((it) => appItemAllowed(app, it) && !sel[it.id] && it.tier !== "不确定").length };
  }
  function appPlanItems(app) {
    const st = appSelStats(app);
    return st.items.map(({ item }) => ({ key: "app:" + app.id + ":" + item.id, id: item.id, name: item.kind === "bundle" ? app.name + ".app" : item.name, path: item.path, size: item.size, action: "quarantine", meta: { appId: app.id, appName: app.name, itemId: item.id, kind: item.kind, section: item.tier || "", bundle: item.kind === "bundle" } }));
  }
  function appsBatchEligible(a) { return !!a.batchEligible && a.installed !== false; }
  function appsBatchStats() {
    const installed = state.data.apps.filter((a) => a.installed !== false);
    const selected = installed.filter((a) => appsBatchEligible(a) && state.sel.appsBatch[a.id]);
    const items = [];
    selected.forEach((a) => {
      a.sections.forEach((s) => s.items.forEach((it) => {
        if (appItemAllowed(a, it) && appDefaultItem(a, it, "depth")) {
          items.push({ key: "appbatch:" + a.id + ":" + it.id, id: it.id, name: a.name + " · " + it.name, path: it.path, size: it.size, action: "quarantine", meta: { appId: a.id, appName: a.name, itemId: it.id, kind: it.kind, bundle: it.kind === "bundle", batch: true } });
        }
      }));
    });
    const skipRunning = installed.filter((a) => a.running && !a.system && !a.self).length;
    const skipProtected = installed.filter((a) => a.system || a.self || a.protected).length;
    const skipOfficial = installed.filter((a) => a.official && !a.running && !a.system && !a.self && !a.protected).length;
    const sharedWarn = [];
    selected.forEach((a) => { if (a.sharedKey && !sharedWarn.includes(a.sharedKey)) sharedWarn.push(a.sharedKey); });
    return { selected, count: selected.length, items, bytes: sum(items, (i) => i.size), skipRunning, skipProtected, skipOfficial, sharedWarn };
  }
  function leftoverSelItems(app) { return (app.leftovers || []).filter((it) => it.selectable && state.sel.leftover[it.id]); }
  function leftoverSelStats(app) { const sel = leftoverSelItems(app); return { items: sel, count: sel.length, bytes: sum(sel, (i) => i.size) }; }
  function leftoverPlanItems(app) { return leftoverSelItems(app).map((it) => ({ key: "lo:" + app.id + ":" + it.id, id: it.id, name: it.name, path: it.path, size: it.size, action: "quarantine", meta: { leftoverId: app.id, itemId: it.id, kind: it.section } })); }

  // ───────────────────────── Large / Dup ─────────────────────────
  function largeVisible() {
    const f = state.filters.large;
    let list = state.data.largeFiles.filter((x) => !x.quarantined);
    return list.slice().sort((a, b) => b.size - a.size);
  }
  function largeSelStats() {
    const sel = state.data.largeFiles.filter((f) => !f.quarantined && !f.protected && state.sel.large[f.id]);
    return { items: sel, count: sel.length, bytes: sum(sel, (f) => f.size) };
  }
  function largePlanItems() {
    return largeSelStats().items.map((f) => ({ key: "large:" + f.id, id: f.id, name: f.name, path: f.path, size: f.size, action: "quarantine", meta: { largeId: f.id } }));
  }
  function dupKeepIndex(g) {
    if (g.hardlink) return -1;
    if (state.sel.dupKeep && state.sel.dupKeep[g.id] != null) {
      const k = state.sel.dupKeep[g.id];
      if (g.copies[k] && !g.copies[k].removed && !g.copies[k].protected) return k;
    }
    const idx = g.copies.findIndex((c) => !c.protected && !c.removed);
    if (!state.sel.dupKeep) state.sel.dupKeep = {};
    state.sel.dupKeep[g.id] = idx;
    return idx;
  }
  function dupRemovable(g) {
    const k = dupKeepIndex(g);
    if (g.hardlink) return [];
    return g.copies.filter((c, i) => i !== k && !c.protected && !c.removed);
  }
  function dupSelectedStats() {
    const items = [];
    state.data.dupGroups.forEach((g) => {
      dupRemovable(g).forEach((c) => { if (state.sel.dupSel[c.id]) items.push({ g, c }); });
    });
    const bytes = sum(items, (x) => x.g.hardlink ? 0 : x.g.size);
    return { items, count: items.length, bytes, uncertain: true };
  }
  function dupPlanItems() {
    return dupSelectedStats().items.map(({ g, c }) => ({ key: "dup:" + c.id, id: c.id, name: g.title, path: c.path, size: g.size, action: "quarantine", meta: { dupGroupId: g.id, copyId: c.id } }));
  }

  // ───────────────────────── Unified plan / revalidate / execute ─────────────────────────
  function makePlan(opts) {
    return Object.assign({
      id: uid("plan"), createdAt: now(), items: [], totals: { count: 0, bytes: 0 },
      executed: false, simulateSkip: false, notes: [], warnings: [],
    }, opts, { totals: { count: opts.items.length, bytes: sum(opts.items, (i) => i.size) } });
  }

  function executePlan(planId, opts) {
    const plan = state.plan;
    if (!plan || plan.id !== planId) return { ok: false, error: "PLAN_EXPIRED" };
    if (plan.executed) return { ok: false, error: "PLAN_ALREADY_EXECUTED" }; // 防重复执行
    plan.executed = true;
    opts = opts || {};
    const simulation = !!opts.simulateSkip || !!plan.simulateSkip;
    const partialDemo = state.demo === "partial";
    const outcomes = [];
    plan.items.forEach((it, idx) => {
      const isLast = idx === plan.items.length - 1;
      let outcome = { item: it, state: "Completed", reason: "", freed: 0, quarantined: 0 };
      if (simulation && isLast) {
        outcome.state = "跳过"; outcome.reason = "执行前复核：状态已变化（已跳过，未删除任何内容）";
      } else if (partialDemo && plan.items.length > 1 && isLast) {
        outcome.state = "跳过"; outcome.reason = plan.scope === "dev" ? "复核时发现项目正在构建，已跳过" : plan.scope === "wt-build" ? "复核时发现正在编译，已跳过" : "复核时发现状态已变化，已跳过";
      } else if (partialDemo && plan.items.length === 1 && ["app", "worktree-remove", "dev"].includes(plan.scope)) {
        outcome.state = "失败"; outcome.reason = plan.scope === "worktree-remove" ? "移除前复核：目录内容已变化，已取消移除" : plan.scope === "app" ? "应用本体文件被占用，部分操作未完成" : "复核时发现项目正在构建，已跳过";
      }
      if (outcome.state === "Completed") {
        if (it.action === "delete" || it.action === "trash") outcome.freed = it.size;
        else if (it.action === "quarantine" || it.action === "worktreeBuild") { outcome.quarantined = it.size; outcome.freed = 0; }
        else if (it.action === "worktreeRemove" || it.action === "pruneRecord") { outcome.freed = 0; outcome.quarantined = 0; }
        outcome.reason = actionReason(it);
      }
      outcomes.push(outcome);
    });
    // 提交数据（只减小/移除计划内对象，绝不增加）
    commitPlan(plan, outcomes);
    const freed = sum(outcomes.filter((o) => o.state === "Completed" || o.state === "部分成功"), (o) => o.freed);
    const quarantined = sum(outcomes.filter((o) => o.state === "Completed" || o.state === "部分成功"), (o) => o.quarantined);
    const skippedBytes = sum(outcomes.filter((o) => o.state === "跳过"), (o) => o.item.size);
    const failedBytes = sum(outcomes.filter((o) => o.state === "失败"), (o) => o.item.size);
    const skippedCount = outcomes.filter((o) => o.state === "跳过").length;
    const failedCount = outcomes.filter((o) => o.state === "失败").length;
    const deletedCount = outcomes.filter((o) => o.state === "Completed" && ["delete", "trash"].includes(o.item.action)).length;
    const quarCount = outcomes.filter((o) => o.state === "Completed" && ["quarantine", "worktreeBuild"].includes(o.item.action)).length;
    const processed = outcomes.filter((o) => o.state === "Completed" || o.state === "部分成功").length;
    const status = failedCount || skippedCount ? "PartiallyCompleted" : "Completed";
    const observedDiskDelta = freed > 0 ? freed - Math.min(mb(12), Math.round(freed * 0.01)) : 0;
    const result = {
      id: uid("result"), planId: plan.id, scope: plan.scope, title: plan.title, status,
      outcomes: outcomes.map((o) => ({ item: o.item, state: o.state, reason: o.reason, freed: o.freed, quarantined: o.quarantined })),
      totals: {
        processed, total: plan.items.length, deletedCount, quarantinedCount: quarCount,
        freed, quarantined, deletedKnownBytes: freed, observedDiskDelta, skippedCount, failedCount, skippedBytes, failedBytes,
        skippedList: outcomes.filter((o) => o.state === "跳过"), failedList: outcomes.filter((o) => o.state === "失败"),
        quarantinedBytes: quarantined,
      },
      createdAt: now(), finishedAt: now(),
      notes: plan.notes || [], backRoute: plan.backRoute || "/", historyKind: plan.historyKind || plan.title,
    };
    state.result = result;
    state.settings.lastCleanupAt = now();
    // 历史记录
    const hist = {
      id: "h-" + result.id, time: now(), kind: plan.historyKind || plan.title, scope: plan.scope, items: plan.items.length,
      freed, quarantined, status: status === "Completed" ? "完成" : "部分完成", statusTone: status === "Completed" ? "live" : "warn",
      detail: plan.historyDetail || summarizeResult(plan, result), outcomes: result.outcomes, deletedCount, quarantinedCount: quarCount, skippedCount, failedCount,
    };
    state.data.history.unshift(hist);
    result.historyId = hist.id;
    state.plan = null;
    state.ui.dialog = null;
    state.route = "/result";
    return { ok: true, result };
  }
  function actionReason(it) {
    if (it.action === "delete") return "已直接删除；空间已释放（下次使用/构建时自动重建）";
    if (it.action === "trash") return "已清空废纸篓；空间已释放（不可恢复）";
    if (it.action === "quarantine") return "已移入隔离区；仍占用磁盘空间，清空隔离区后才释放（可恢复）";
    if (it.action === "worktreeBuild") return "已清理构建产物；Worktree 本体、源代码与分支保持不变";
    if (it.action === "worktreeRemove") return "已移除 Worktree（使用原生 git worktree remove，未使用 --force）；分支已保留";
    if (it.action === "pruneRecord") return "已清理失效的 Worktree 注册记录；未删除任何现存目录";
    return "已完成";
  }
  function summarizeResult(plan, r) {
    const parts = [];
    if (r.totals.freed > 0) parts.push(`实际释放 ${fmt(r.totals.freed)}`);
    if (r.totals.quarantined > 0) parts.push(`移入隔离区 ${fmt(r.totals.quarantined)}（未释放空间）`);
    if (r.totals.skippedCount) parts.push(`跳过 ${r.totals.skippedCount} 项`);
    if (r.totals.failedCount) parts.push(`失败 ${r.totals.failedCount} 项`);
    return parts.join(" · ") || "已完成（无空间变化）";
  }
  function addQuarantine(entry) { state.data.quarantine.unshift(Object.assign({ id: uid("q"), time: now(), state: "quarantined", expires: null, conflict: false }, entry)); }
  function commitPlan(plan, outcomes) {
    const d = state.data;
    const done = outcomes.filter((o) => o.state === "Completed");
    if (plan.scope === "smart") {
      done.forEach((o) => {
        const it = state.smartInit.find((x) => x.id === o.item.meta.smartId); if (!it) return;
        it.cleaned = true;
        if (it.action === "quarantine") addQuarantine({ name: it.name, orig: it.path, size: it.size, kind: "智能清理 · " + it.tag });
        delete state.sel.smart[it.id];
      });
    } else if (plan.scope === "rust") {
      const sc = plan.meta && plan.meta.scenarioKey ? d.rustScenarios[plan.meta.scenarioKey] : rustScenario();
      done.forEach((o) => {
        const row = sc.rows.find((r) => r.id === o.item.meta.rustRowId); if (!row) return;
        row.size = 0; row.status = "cleaned"; row.note = "已清理";
        const proj = d.projects.find((p) => p.rustScenario === sc.id) || d.projects.find((p) => p.id === sc.projectId);
        if (proj) {
          proj.components.build = Math.max(0, proj.components.build - o.freed);
          proj.cleanable = Math.max(0, proj.cleanable - o.freed);
          proj.total = proj.components.source + proj.components.build + proj.components.deps + proj.components.other;
          proj.reclaimable = proj.status === "protected" ? 0 : proj.cleanable;
          proj.eligible = proj.cleanable > 0 && proj.status !== "protected" && proj.status !== "building" && proj.status !== "unknown" && proj.status !== "clean";
          proj.r1Eligible = proj.eligible && proj.eco === "Rust";
        }
        delete state.sel.rust[row.id];
      });
      // 该场景用户选择中，已清理项之后清除；其他可选行保持默认
    } else if (plan.scope === "dev") {
      done.forEach((o) => {
        const p = d.projects.find((x) => x.id === o.item.meta.projectId); if (!p) return;
        const cut = Math.min(o.freed, p.cleanable);
        p.cleanable = Math.max(0, p.cleanable - cut);
        // 先抵扣 build，再抵扣 deps
        let left = cut;
        const fromBuild = Math.min(p.components.build, left); p.components.build -= fromBuild; left -= fromBuild;
        if (left > 0) { const fromDeps = Math.min(p.components.deps, left); p.components.deps -= fromDeps; left -= fromDeps; }
        if (left > 0) p.components.other = Math.max(0, p.components.other - left);
        p.total = p.components.source + p.components.build + p.components.deps + p.components.other;
        p.reclaimable = p.status === "protected" ? 0 : p.cleanable;
        p.cleanedAt = now();
        p.status = p.status === "protected" ? "protected" : p.cleanable > 0 ? p.status : "clean";
        p.eligible = p.cleanable > 0 && p.status !== "protected" && p.status !== "building" && p.status !== "unknown" && p.status !== "clean";
        p.r1Eligible = p.eligible && p.eco === "Rust";
        // 同步 Rust 场景中对应行（若清理的是 Rust 增量，场景展示保持一致）
        if (p.rustScenario && p.eco === "Rust") {
          const sc = d.rustScenarios[p.rustScenario];
          if (sc) { let rem = o.freed; sc.rows.forEach((r) => { if (rem <= 0) return; if (r.status === "cleanable" && r.flags.light) { const take = Math.min(r.size, rem); r.size -= take; rem -= take; if (r.size === 0) { r.status = "cleaned"; } } }); }
        }
        delete state.sel.dev[p.id];
      });
    } else if (plan.scope === "wt-build") {
      done.forEach((o) => {
        const w = d.worktrees.find((x) => x.id === o.item.meta.wtId); if (!w) return;
        w.build = Math.max(0, w.build - (o.freed || o.quarantined || 0));
        refreshWorktree(w); delete state.sel.wt[w.id];
      });
    } else if (plan.scope === "worktree-remove") {
      done.forEach((o) => {
        const w = d.worktrees.find((x) => x.id === o.item.meta.wtId); if (!w) return;
        w.removed = true; w.branchKept = true; w.removedAt = now();
        if (state.ui.wtSel === w.id) state.ui.wtSel = null;
      });
    } else if (plan.scope === "prune-record") {
      done.forEach((o) => { const w = d.worktrees.find((x) => x.id === o.item.meta.wtId); if (w) { w.removed = true; w.pruned = true; } if (state.ui.wtSel === (w && w.id)) state.ui.wtSel = null; });
    } else if (plan.scope === "app") {
      done.forEach((o) => {
        const app = d.apps.find((a) => a.id === o.item.meta.appId); if (!app) return;
        const it = app.sections.flatMap((s) => s.items).find((x) => x.id === o.item.meta.itemId);
        if (it) { it.cleaned = true; it.size = 0; }
        if (o.item.meta.bundle) { app.installed = false; if (state.ui.appSel === app.id) state.ui.appSel = null; }
        if (o.item.action === "quarantine") addQuarantine({ name: o.item.meta.bundle ? app.name + ".app" : o.item.name, orig: o.item.path, size: o.item.size, kind: "应用卸载 · " + app.name });
      });
      d.apps.forEach((a) => { if (a.installed === false) return; a.confirmedAssoc = a.sections.filter((s) => ["regen", "appdata", "system"].includes(s.id)).flatMap((s) => s.items).filter((it) => ["exact", "strong"].includes(it.ev) && !it.requiresAdmin && !it.officialOnly && !it.sharedKey && it.tier !== "不确定").reduce((n, it) => n + it.size, 0); a.total = mb(a.bundle) + a.confirmedAssoc; });
    } else if (plan.scope === "app-batch") {
      const touched = {};
      done.forEach((o) => {
        const app = d.apps.find((a) => a.id === o.item.meta.appId); if (!app) return;
        const it = app.sections.flatMap((s) => s.items).find((x) => x.id === o.item.meta.itemId);
        if (it) { it.cleaned = true; it.size = 0; }
        if (o.item.meta.bundle) { app.installed = false; touched[app.id] = app; if (state.ui.appSel === app.id) state.ui.appSel = null; }
        addQuarantine({ name: o.item.meta.bundle ? app.name + ".app" : o.item.name, orig: o.item.path, size: o.item.size, kind: "批量卸载 · " + app.name });
        delete state.sel.appsBatch[app.id];
      });
      d.apps.forEach((a) => { if (a.installed === false) return; a.confirmedAssoc = a.sections.filter((s) => ["regen", "appdata", "system"].includes(s.id)).flatMap((s) => s.items).filter((it) => ["exact", "strong"].includes(it.ev) && !it.requiresAdmin && !it.officialOnly && !it.sharedKey && it.tier !== "不确定").reduce((n, it) => n + it.size, 0); a.total = mb(a.bundle) + a.confirmedAssoc; });
    } else if (plan.scope === "leftover") {
      done.forEach((o) => {
        const app = d.leftovers.find((a) => a.id === o.item.meta.leftoverId); if (!app) return;
        app.leftovers = app.leftovers.filter((x) => x.id !== o.item.meta.itemId);
        addQuarantine({ name: o.item.name, orig: o.item.path, size: o.item.size, kind: "已卸载残留 · " + app.name });
        delete state.sel.leftover[o.item.id];
      });
    } else if (plan.scope === "large") {
      done.forEach((o) => {
        const f = d.largeFiles.find((x) => x.id === o.item.meta.largeId); if (!f) return;
        f.quarantined = true; addQuarantine({ name: f.name, orig: f.path, size: f.size, kind: "大文件" });
        delete state.sel.large[f.id];
      });
    } else if (plan.scope === "dup") {
      done.forEach((o) => {
        const g = d.dupGroups.find((x) => x.id === o.item.meta.dupGroupId); if (!g) return;
        const c = g.copies.find((x) => x.id === o.item.meta.copyId); if (!c) return;
        c.removed = true; addQuarantine({ name: o.item.name, orig: c.path, size: o.item.size, kind: "重复文件副本" });
        delete state.sel.dupSel[c.id];
      });
    } else if (plan.scope === "purge") {
      const ids = new Set(done.map((o) => o.item.meta.quarantineId));
      d.quarantine = d.quarantine.filter((q) => !ids.has(q.id));
    }
    if (state.settings) state.settings.lastScanAt = state.settings.lastScanAt;
  }
  function refreshWorktree(w) {
    // 保留 removed 标记，重新计算派生字段
    const oldRemoved = w.removed, oldPruned = w.pruned;
    window.CD.finalizeWorktree ? window.CD.finalizeWorktree(w) : null;
    w.removed = oldRemoved; w.pruned = oldPruned;
  }

  // ───────────────────────── Quarantine actions ─────────────────────────
  function quarantineStats() {
    const entries = state.data.quarantine;
    return { count: entries.length, bytes: sum(entries, (q) => q.size) };
  }
  function restoreEntry(id) {
    const q = state.data.quarantine.find((x) => x.id === id);
    if (!q) return { ok: false, error: "该隔离项不存在" };
    if (q.conflict) return { ok: false, error: "原位置已有新文件，未覆盖；请先移动或重命名现有文件后重试（恢复冲突）" };
    state.data.quarantine = state.data.quarantine.filter((x) => x.id !== id);
    state.data.history.unshift({ id: "h-" + uid("restore"), time: now(), kind: "恢复隔离项", scope: "restore", items: 1, freed: 0, quarantined: 0, status: "完成", statusTone: "live", detail: `已将 ${q.name} 恢复到原位置（${q.orig}）；恢复不涉及空间释放`, outcomes: [{ name: q.name, state: "成功", note: "已恢复原位置", size: q.size, freed: 0 }] });
    return { ok: true, entry: q };
  }
  function purgeEntries(ids) {
    const set = new Set(ids); const list = state.data.quarantine.filter((q) => set.has(q.id));
    if (!list.length) return { ok: false, error: "没有可清理的隔离项" };
    const freed = sum(list, (q) => q.size);
    state.data.quarantine = state.data.quarantine.filter((q) => !set.has(q.id));
    state.data.history.unshift({ id: "h-" + uid("purge"), time: now(), kind: list.length > 1 ? "清空隔离区" : "彻底删除隔离项", scope: "purge", items: list.length, freed, quarantined: 0, status: "完成", statusTone: "live", detail: `永久删除隔离区 ${list.length} 项，实际释放 ${fmt(freed)}；不可恢复`, outcomes: list.map((q) => ({ name: q.name, state: "成功", note: "已彻底删除", size: q.size, freed: q.size })) });
    state.settings.lastCleanupAt = now();
    return { ok: true, freed, count: list.length };
  }

  // ───────────────────────── Disk ─────────────────────────
  function diskNodeAt(path) {
    let node = state.data.diskTree; const trail = [node];
    for (const idx of path) { if (node.children && node.children[idx]) { node = node.children[idx]; trail.push(node); } else break; }
    return { node, trail };
  }
  function diskChildren(node) {
    let kids = (node.children || []).slice();
    if (state.ui.diskKind !== "all") kids = kids.filter((k) => k.kind === state.ui.diskKind);
    return kids.sort((a, b) => (b.size == null ? -1 : b.size) - (a.size == null ? -1 : a.size)).map((k) => Object.assign({}, k, { origIndex: node.children.indexOf(k) }));
  }

  window.M = {
    state, init, resetAll, routeAllowed, freshTransient,
    esc, fmt, fmtSigned, pct, sum, uid, now, clone, mb, MB, GB,
    STATUS_LABEL,
    smartVisibleGroups, smartEligible, smartDefaultSelection, smartSelStats, smartPlanItems,
    devRootProjects, devEligible, devFilteredProjects, devStats, devPlanItems, devSelAllEligible,
    rustScenario, rustMode, rustRowInfo, rustSelectableRows, rustDefaultSelection, rustResetSelection, rustSelStats, rustPlanItems,
    wtActive, wtRepos, wtStatusGroup, wtRepoSummary, wtVisible, wtSelStats, wtPlanItems, refreshWorktree,
    appsList, appItemAllowed, appDefaultItem, appEnsure, appMode, appSetMode, appSectionsView, appSelStats, appPlanItems, appsBatchEligible, appsBatchStats, leftoverSelStats, leftoverPlanItems,
    largeVisible, largeSelStats, largePlanItems, dupKeepIndex, dupRemovable, dupSelectedStats, dupPlanItems,
    makePlan, executePlan, quarantineStats, restoreEntry, purgeEntries, diskNodeAt, diskChildren, appRank,
  };
})();