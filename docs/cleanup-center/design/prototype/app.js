/* MuxLayer Cleanup Center R0.1 原型应用壳、路由、对话框与事件（仅原型；不接触真实磁盘） */
(function () {
  "use strict";
  const M = window.M, UI = window.UI, V = window.VIEWS;
  const esc = M.esc;
  const $ = (id) => document.getElementById(id);
  const ROUTES = ["/smart", "/dev", "/dev/rust", "/dev/worktrees", "/dev/caches", "/dev/agents", "/apps", "/disk", "/disk/large", "/disk/duplicates", "/disk-basic", "/history", "/quarantine", "/settings", "/result"];
  const TITLES = {
    "/smart": "智能清理", "/dev": "开发清理", "/dev/rust": "开发清理 / Rust 构建产物", "/dev/worktrees": "开发清理 / Git Worktree", "/dev/caches": "开发清理 / 全局缓存", "/dev/agents": "开发清理 / Agent 遗留",
    "/apps": "应用卸载", "/disk": "磁盘分析", "/disk/large": "磁盘分析 / 大文件", "/disk/duplicates": "磁盘分析 / 重复文件", "/disk-basic": "磁盘占用", "/history": "清理历史", "/quarantine": "隔离区", "/settings": "设置与保护规则", "/result": "清理结果",
  };
  let smartTimer = null, devTimer = null;
  let lastScroll = { route: null, key: null, top: 0 };

  function toast(msg) {
    const root = $("toast-root"); if (!root) return;
    const el = document.createElement("div"); el.className = "toast";
    el.innerHTML = `${UI.ic("info")}<span>${esc(msg)}</span>`;
    root.appendChild(el); setTimeout(() => el.remove(), 2800);
  }
  function setTheme(t) { M.state.theme = t; document.documentElement.setAttribute("data-theme", t); }

  function parseHash() { const p = (location.hash || "").replace(/^#/, "").split("?")[0]; return ROUTES.includes(p) ? p : null; }
  function go(p) {
    if (!ROUTES.includes(p)) p = M.state.protoMode === "r1" ? "/dev" : "/smart";
    const changed = M.state.route !== p;
    if (changed) { M.state.ui.projectSel = null; M.state.ui.wtSel = null; M.state.ui.appSel = null; M.state.ui.historySel = null; M.state.ui.dialog = null; M.state.ui.simulateSkip = false; M.state.plan = null; }
    M.state.route = p;
    try { if (location.hash !== "#" + p) location.hash = "#" + p; } catch (e) { /* ignore */ }
    render();
  }

  // ───────────────────────── Shell ─────────────────────────
  function sidebar() {
    const items = [["grid", "模型路径"], ["box", "供应商"], ["activity", "请求"], ["chat", "会话"], ["bot", "Agent"], ["blocks", "扩展"]];
    return `<aside class="sidebar">
      <div class="brand"><span class="brand-mark">M</span><span class="brand-name">MuxLayer</span></div>
      <div class="side-scroll">
        <div class="nav-label">工作台</div>
        ${items.map(([ic, label]) => `<button class="nav-item" type="button" data-action="nav-stub" data-label="${esc(label)}">${UI.ic(ic)}<span>${esc(label)}</span></button>`).join("")}
        <button class="nav-item active" type="button" data-go="${M.state.protoMode === "r1" ? "/dev" : "/smart"}">${UI.ic("sparkles")}<span>清理</span><span class="new-dot">新</span></button>
        <button class="nav-item" type="button" data-action="nav-stub" data-label="网络">${UI.ic("network")}<span>网络</span></button>
      </div>
      <div class="side-foot"><button class="nav-item" type="button" data-go="/settings">${UI.ic("settings")}<span>设置</span></button></div>
    </aside>`;
  }
  function topbar() {
    const st = M.state;
    return `<header class="topbar">
      <span class="topbar-title">清理中心</span><span class="muted">·</span><span class="secondary">${esc(TITLES[st.route] || "")}</span>
      <span class="spacer"></span>
      <div class="proto-controls" role="group" aria-label="原型预览控制（非正式产品功能）">
        <span class="proto-badge">原型预览</span>
        <label class="proto-inline">视图 ${UI.select("proto-mode", st.protoMode, [["full", "完整产品"], ["r1", "R1 实施"]], 'aria-label="原型视图：完整产品或 R1 实施"')}</label>
        <label class="proto-inline">状态 ${UI.select("demo-state", st.demo, [["normal", "正常"], ["partial", "部分失败"], ["permission", "权限受限"], ["empty", "无结果"]], 'aria-label="状态演示"')}</label>
      </div>
      <span class="tag outline" title="所有数据均为虚构示意，不读取真实磁盘">示意数据</span>
      <button class="btn btn-ghost btn-sm" type="button" data-action="theme-toggle" aria-label="切换深浅色" title="切换深浅色">${UI.ic(st.theme === "dark" ? "sun" : "moon")}</button>
    </header>`;
  }
  function subnav() {
    const st = M.state, r = st.route, r1 = st.protoMode === "r1", q = M.quarantineStats();
    const tab = (to, label, icon, match) => `<button class="subnav-tab ${match ? "active" : ""}" type="button" data-go="${to}">${UI.ic(icon)}${esc(label)}</button>`;
    const devActive = r.startsWith("/dev");
    const diskActive = r === "/disk" || r === "/disk/large" || r === "/disk/duplicates";
    const mainTabs = r1
      ? [tab("/dev", "开发清理", "term", devActive), tab("/disk-basic", "磁盘占用", "drive", r === "/disk-basic")]
      : [tab("/smart", "智能清理", "sparkles", r === "/smart"), tab("/apps", "应用卸载", "app", r === "/apps"), tab("/dev", "开发清理", "term", devActive), tab("/disk", "磁盘分析", "drive", diskActive)];
    const util = [["/history", "历史", "history"], ["/quarantine", "隔离区", "lock"], ["/settings", "设置", "settings"]].filter(([to]) => !(r1 && to === "/quarantine"));
    return `<nav class="subnav" aria-label="清理中心导航">
      ${mainTabs.join("")}<span class="spacer"></span>
      ${util.map(([to, label, icon]) => `<button class="subnav-util ${r === to ? "active" : ""}" type="button" data-go="${to}">${UI.ic(icon)}${label}${to === "/quarantine" && q.count ? `<span class="count">${q.count}</span>` : ""}</button>`).join("")}
    </nav>`;
  }

  // ───────────────────────── Views dispatch ─────────────────────────
  function currentContent() {
    const r = M.state.route;
    let main = "", inspector = "";
    if (r === "/smart") main = V.SmartView();
    else if (r === "/dev") { const v = V.DevView(); main = v.main; inspector = v.inspector; }
    else if (r === "/dev/rust") main = V.RustView();
    else if (r === "/dev/worktrees") { const v = V.WorktreesView(); main = v.main; inspector = v.inspector; }
    else if (r === "/dev/caches") main = V.CachesView();
    else if (r === "/dev/agents") main = V.AgentsView();
    else if (r === "/disk-basic") main = V.DiskBasicView();
    else if (r === "/apps") { main = V.AppsView(); if (M.state.ui.appSel) inspector = V.AppInspector(); }
    else if (r === "/disk") main = V.DiskView();
    else if (r === "/disk/large") main = V.LargeFilesView();
    else if (r === "/disk/duplicates") main = V.DupView();
    else if (r === "/history") { const v = V.HistoryView(); main = v.main; inspector = v.inspector; }
    else if (r === "/quarantine") main = V.QuarantineView();
    else if (r === "/settings") main = V.SettingsView();
    else if (r === "/result") main = V.ResultView();
    if (!main) main = `<div class="view-main"><div class="view-scroll"><div class="section">${UI.empty("页面不存在", "返回清理中心首页。")}</div></div></div>`;
    return `<div class="content ${inspector ? "has-inspector" : ""}">${main}${inspector}</div>`;
  }

  function render() {
    const st = M.state;
    if (!M.routeAllowed(st.route, st.protoMode)) { st.route = st.protoMode === "r1" ? "/dev" : "/smart"; }
    setTheme(st.theme);
    document.title = "MuxLayer 清理中心 · R0.1 静态原型（示意数据）";
    const oldScroller = document.querySelector(".view-scroll");
    const oldKey = oldScroller ? oldScroller.getAttribute("data-scroll") : null;
    const oldTop = oldScroller ? oldScroller.scrollTop : 0;
    const oldRoute = lastScroll.route;
    const app = $("app");
    app.innerHTML = sidebar() + `<div class="main">${topbar()}${subnav()}${currentContent()}</div>`;
    if (oldRoute === st.route && oldKey) {
      const ns = document.querySelector(`.view-scroll[data-scroll="${oldKey}"]`);
      if (ns) ns.scrollTop = oldTop;
    }
    lastScroll = { route: st.route, key: oldKey, top: oldTop };
    app.querySelectorAll('input[data-partial="true"]').forEach((el) => { el.indeterminate = true; });
    const tm = $("treemap"); if (tm) drawTreemap(tm);
    renderDialog();
    if (st.ui.focusId) {
      const el = $(st.ui.focusId);
      if (el) { el.focus(); if (el.setSelectionRange && typeof el.value === "string") { try { el.setSelectionRange(el.value.length, el.value.length); } catch (e) {} } }
      st.ui.focusId = null;
    }
  }

  // ───────────────────────── Dialog ─────────────────────────
  function openDialog(d, preFocus) {
    const st = M.state;
    const ae = preFocus || document.activeElement;
    st.ui.preFocus = ae && ae.getAttribute ? (ae.id ? { id: ae.id } : ae.getAttribute("data-action") ? { action: ae.getAttribute("data-action"), id: ae.getAttribute("data-id") || "" } : null) : null;
    st.ui.dialog = d; st.ui.dialogError = null; st.ui.simulateSkip = false;
    render();
  }
  function closeDialog() {
    const st = M.state;
    st.ui.dialog = null; st.ui.dialogError = null; st.ui.simulateSkip = false; st.plan = null;
    render();
    const pf = st.ui.preFocus; st.ui.preFocus = null;
    if (pf) {
      let el = pf.id ? $(pf.id) : null;
      if (!el && pf.action) el = document.querySelector(`[data-action="${pf.action}"]${pf.id ? `[data-id="${CSS.escape(pf.id)}"]` : ""}`);
      if (el && typeof el.focus === "function") el.focus();
    }
  }
  function planActionLabel(a) {
    return { delete: "直接删除", quarantine: "移入隔离区", trash: "清空废纸篓", worktreeBuild: "清理构建产物（直接删除）", worktreeRemove: "移除 Worktree（保留分支）", pruneRecord: "清理失效注册记录" }[a] || a;
  }
  function renderDialog() {
    const st = M.state, d = st.ui.dialog, root = $("overlay-root");
    if (!d) { root.innerHTML = ""; return; }
    let title = "", body = "", foot = "", wide = false;
    const closeBtn = `<button class="icon-btn" type="button" data-action="dialog-close" aria-label="关闭对话框">${UI.ic("x")}</button>`;
    if (d.type === "plan") {
      const p = st.plan;
      if (!p) { root.innerHTML = ""; return; }
      wide = p.items.length > 6 || p.wide;
      title = p.dialogTitle || p.title;
      const checkHtml = p.checkRows ? `<div class="checklist">${p.checkRows.map(([okTxt, label, detail]) => `<div class="check-row"><span class="tag ${okTxt === "warn" ? "warn" : okTxt === "bad" ? "bad" : "live"}">${esc(okTxt === "warn" ? "需注意" : okTxt === "bad" ? "阻止" : "通过")}</span><div class="grow"><div class="fw5" style="font-size:12px">${esc(label)}</div>${detail ? `<div class="sub muted">${esc(detail)}</div>` : ""}</div></div>`).join("")}</div>` : "";
      const itemsHtml = p.items.map((it) => `<div class="cl-row"><span class="tag outline">${esc(planActionLabel(it.action))}</span><div class="grow" style="min-width:0"><div class="fw5" style="font-size:12px">${esc(it.name)}</div>${it.path ? `<div class="mono muted" style="font-size:11px;overflow-wrap:anywhere">${esc(it.path)}</div>` : ""}${it.note ? `<div class="muted" style="font-size:11px">${esc(it.note)}</div>` : ""}</div><span class="amt">${M.fmt(it.size)}</span></div>`).join("");
      body = `
        ${UI.notice(p.alertTone || "warn", "alert", p.alertHtml || "请确认以下清理清单。")}
        ${p.summaryRows && p.summaryRows.length ? UI.kv(p.summaryRows) : ""}
        ${checkHtml}
        <div><div class="fw6" style="font-size:12px;margin-bottom:5px">清理计划快照（${p.items.length} 项 · ${M.fmt(p.totals.bytes)}）</div><div class="confirm-list">${itemsHtml || `<div class="cl-row">（空）</div>`}</div></div>
        ${(p.notes || []).map((n) => `<div class="secondary" style="font-size:12px">${esc(n)}</div>`).join("")}
        ${(p.warnings || []).map((w) => UI.notice("warn", "alert", esc(w))).join("")}
        ${p.items.length ? `<label class="proto-check"><input type="checkbox" id="simulate-skip" data-change="simulate-skip" ${st.ui.simulateSkip ? "checked" : ""} /> <span>原型演示：执行前复核使最后一项被跳过（只跳过 / 缩小范围，不扩大计划）</span></label>` : ""}
        <div class="sub muted" style="font-size:11px">清单来自生成计划时的快照。执行前复核只会跳过或缩小范围，绝不会加入计划外的对象；计划只执行一次，取消不会产生任何执行记录。</div>`;
      const danger = p.confirmDanger ? "btn btn-danger" : "btn-primary";
      foot = `<button class="btn" type="button" data-action="dialog-close" data-autofocus>取消</button><button class="${danger}" type="button" data-action="dialog-confirm-plan">${esc(p.confirmLabel || "确认执行")}</button>`;
    } else if (d.type === "permissions") {
      wide = true;
      title = "权限说明";
      body = `
        <p style="margin:0" class="secondary">清理中心以普通用户权限运行：<b>不会以 root 运行，不会安装特权 Helper，不会要求你关闭系统保护机制</b>，也不会强制申请完全磁盘访问权限。以下目录受系统隐私保护，未授权时会被跳过并标记为「无法访问」（<b>不计入容量</b>）：</p>
        <div class="confirm-list">
          ${[["~/Library/Safari", "浏览器数据（受系统隐私保护）", "容量未知"], ["~/Library/Mail", "邮件数据（受系统隐私保护）", "容量未知"], ["~/Library/Messages", "信息数据库（受系统隐私保护）", "容量未知"], ["/Library/LaunchDaemons · /Library/PrivilegedHelperTools", "系统级组件（需要管理员权限）", "只读展示，不自动处理"]].map(([p, dsc, s]) => `<div class="cl-row"><div class="grow"><div class="mono" style="font-size:11px">${esc(p)}</div><div class="muted" style="font-size:11px">${esc(dsc)}</div></div><span class="amt secondary">${esc(s)}</span></div>`).join("")}
        </div>
        <p class="secondary" style="margin:0;font-size:12px">如需扫描这些目录，可自行在 <b>系统设置 › 隐私与安全性 › 完全磁盘访问权限</b> 中手动添加 MuxLayer。管理员权限项目将跳过并引导使用官方卸载程序。</p>`;
      foot = `<button class="btn" type="button" data-action="dialog-close" data-autofocus>关闭</button><button class="btn-primary" type="button" data-action="open-system-settings">打开系统设置（示意）</button>`;
    } else if (d.type === "add-root") {
      title = "添加开发目录";
      const presets = st.data.devRootPresets.filter((r) => !st.settings.devRoots.includes(r));
      body = `<p class="secondary" style="margin:0">选择一个或多个虚构的开发目录（示意数据，不访问真实磁盘）：</p>
        <div class="panel">${presets.length ? presets.map((r) => `<label class="panel-row" style="cursor:pointer"><input type="checkbox" class="cb preset-root" value="${esc(r)}" /> <span class="mono">${esc(r)}</span></label>`).join("") : `<div class="panel-row"><span class="muted">所有预设目录都已添加</span></div>`}</div>
        <div class="sub muted" style="font-size:11px">正式产品中此处使用系统目录选择器；不会默认递归整个个人目录。</div>`;
      foot = `<button class="btn" type="button" data-action="dialog-close" data-autofocus>取消</button><button class="btn-primary" type="button" data-action="dialog-confirm-add-root">添加所选目录</button>`;
    } else if (d.type === "restore") {
      const q = st.data.quarantine.find((x) => x.id === d.id);
      title = "恢复隔离项";
      body = `
        <p style="margin:0">将把 <b>${esc(q.name)}</b> 恢复到原位置：</p>
        <div class="mono secondary" style="font-size:12px;overflow-wrap:anywhere">${esc(q.orig)}</div>
        ${UI.kv([["大小", M.fmt(q.size)], ["隔离时间", q.time], ["恢复前检查", "原位置不存在 · 文件身份一致 · 不覆盖现有文件"]])}
        ${q.conflict ? UI.notice("warn", "alert", `${esc(q.conflictNote || "原路径已被占用，恢复时会产生冲突，不会覆盖现有文件。")}`) : ""}
        ${st.ui.dialogError ? `<div class="notice bad" role="alert">${UI.ic("alert")}<div class="grow">${esc(st.ui.dialogError)}</div></div>` : ""}`;
      foot = `<button class="btn" type="button" data-action="dialog-close" data-autofocus>取消</button><button class="btn-primary" type="button" data-action="dialog-confirm-restore" data-id="${q.id}">恢复</button>`;
    } else if (d.type === "purge-single") {
      const q = st.data.quarantine.find((x) => x.id === d.id);
      title = "彻底删除隔离项";
      body = `${UI.notice("bad", "alert", `<b>不可恢复。</b>将永久删除 <b>${esc(q.name)}</b>（${M.fmt(q.size)}），并释放相应空间。`)}`;
      foot = `<button class="btn" type="button" data-action="dialog-close" data-autofocus>取消</button><button class="btn btn-danger" type="button" data-action="dialog-confirm-purge" data-ids="${q.id}">彻底删除</button>`;
    } else if (d.type === "purge-all") {
      const list = st.data.quarantine, total = M.sum(list, (q) => q.size);
      wide = list.length > 6;
      title = "清空隔离区";
      body = `${UI.notice("bad", "alert", `<b>不可恢复。</b>将永久删除隔离区中的 ${list.length} 项（${M.fmt(total)}），之后无法恢复；此操作才会真正释放约 ${M.fmt(total)} 空间。`)}
        <div class="confirm-list">${list.map((q) => `<div class="cl-row"><div class="grow"><div class="fw5" style="font-size:12px">${esc(q.name)}</div><div class="muted mono" style="font-size:11px;overflow-wrap:anywhere">${esc(q.orig)}</div></div><span class="amt">${M.fmt(q.size)}</span></div>`).join("")}</div>`;
      foot = `<button class="btn" type="button" data-action="dialog-close" data-autofocus>取消</button><button class="btn btn-danger" type="button" data-action="dialog-confirm-purge" data-ids="${list.map((q) => q.id).join(",")}">彻底删除并释放空间</button>`;
    } else if (d.type === "reset") {
      title = "重置演示数据";
      body = `<p style="margin:0">将丢弃当前原型中的所有选择、清理结果、历史与隔离区变化，恢复为初始示意数据。此操作不会影响任何真实文件。</p>`;
      foot = `<button class="btn" type="button" data-action="dialog-close" data-autofocus>取消</button><button class="btn-primary" type="button" data-action="dialog-confirm-reset">重置</button>`;
    }
    root.innerHTML = `<div class="overlay"><div class="backdrop" data-action="dialog-close"></div>
      <div class="dialog ${wide ? "wide" : ""}" role="dialog" aria-modal="true" aria-labelledby="dlg-title">
        <div class="dialog-head"><h2 id="dlg-title">${esc(title)}</h2>${closeBtn}</div>
        <div class="dialog-body">${body}</div>
        <div class="dialog-foot">${foot}</div>
      </div></div>`;
    const dlg = root.querySelector(".dialog");
    if (dlg && !dlg.contains(document.activeElement)) {
      const target = dlg.querySelector("[data-autofocus]") || dlg.querySelector("button, input, select");
      if (target) target.focus();
    }
  }

  // ───────────────────────── Plan builders ─────────────────────────
  function openPlan(plan) {
    M.state.plan = plan;
    M.state.ui.simulateSkip = false;
    openDialog({ type: "plan" });
  }
  function backRouteOfPlan() { const p = M.state.plan; return p && p.backRoute ? p.backRoute : "/"; }
  function handleSmartOpenPlan() {
    if (M.state.ui.smartScan.phase !== "results" || M.state.demo === "empty") return;
    const items = M.smartPlanItems(); if (!items.length) return;
    const st = M.smartSelStats();
    const warnings = [];
    if (st.quarBytes || st.trashBytes) warnings.push("包含需确认项：移入隔离区的项不会立即释放空间，清空隔离区后才释放；清空废纸篓不可恢复。");
    openPlan(M.makePlan({
      scope: "smart", title: "智能清理", dialogTitle: "确认清理", historyKind: "智能清理", items, confirmLabel: `执行清理（${items.length} 项）`,
      alertHtml: `${st.deleteBytes ? `<b>直接删除 ${M.fmt(st.deleteBytes)}</b>（立即释放，不可恢复，可自动重建）；` : ""}${st.quarBytes ? ` <b>移入隔离区 ${M.fmt(st.quarBytes)}</b>（未释放空间，可恢复）；` : ""}${st.trashBytes ? ` <b>清空废纸篓 ${M.fmt(st.trashBytes)}</b>（不可恢复）。` : ""} 执行前逐项复核。`,
      backRoute: "/smart", warnings,
      notes: ["清单来自生成计划时的快照；执行前复核只会跳过或缩小范围，不会加入计划外对象。"],
      summaryRows: [["选中项目", `${st.count} 项`], ["直接释放（预计）", M.fmt(st.deleteBytes + st.trashBytes)], ["移入隔离区（未释放）", M.fmt(st.quarBytes)]],
    }));
  }
  function handleRustOpenPlan() {
    const items = M.rustPlanItems(); if (!items.length) return;
    const sc = M.rustScenario(), mode = M.rustMode(), modeLabel = { light: "轻量清理", standard: "标准清理", full: "完整构建清理", custom: "自定义清理" }[mode];
    const warnings = [];
    if (sc.buildState === "building") warnings.push("项目正在编译，暂时无法清理。");
    if (sc.buildState === "unknown") warnings.push("构建状态无法确认，保守处理：本次不提供可清理项。");
    if (sc.shared) warnings.push("共享构建目录由多个项目共用，默认保护。");
    openPlan(M.makePlan({
      scope: "rust", title: `清理 Rust 构建产物 · ${sc.projectName}`, dialogTitle: "确认清理 Rust 构建产物",
      historyKind: `开发清理 · Rust 构建产物（${sc.projectName}）`, items, confirmLabel: `确认清理 ${items.length} 项`,
      alertHtml: `以下构建产物将<b>直接删除</b>并立即释放空间，删除后不可恢复（可重新构建）。不会删除源代码、最终二进制、lock 文件与无法识别的文件。`,
      backRoute: "/dev/rust",
      summaryRows: [["项目", sc.projectName + " · " + sc.projectPath], ["模式", modeLabel + (M.state.protoMode === "r1" ? "（R1）" : "")], ["目标目录", sc.targetDir + " · " + sc.buildDirNote], ["预计释放", `<b>${M.fmt(M.sum(items, (i) => i.size))}</b>`], ["执行前检查", "重新验证构建状态（未在编译）与目录未变化；只跳过/缩小，不扩大计划"]],
      warnings,
      notes: ["自定义模式下只有勾选的对象进入计划快照；切换模式会重置为对应模式的默认选择范围。"],
      meta: { scenarioKey: M.state.ui.rustScenario, mode },
    }));
  }
  function handleDevOpenPlan() {
    const items = M.devPlanItems(); if (!items.length) return;
    const stats = M.devStats();
    openPlan(M.makePlan({
      scope: "dev", title: `批量清理开发构建缓存（${items.length} 个项目）`, dialogTitle: "确认批量清理开发构建缓存",
      historyKind: `开发清理 · 批量构建缓存（${items.length} 个项目）`, items, confirmLabel: `清理 ${items.length} 个项目`,
      alertHtml: `将<b>直接删除</b>所选项目的可重建构建缓存（${M.fmt(stats.bytes)}），并立即释放空间；删除后不可恢复（可重新构建/安装）。源代码、lock 文件、最终二进制与受保护项不会进入计划。`,
      backRoute: "/dev",
      summaryRows: [["已选项目", `${stats.count} 个`], ["清理对象", `${stats.cleanItemCount} 个`], ["预计释放", `<b>${M.fmt(stats.bytes)}</b>`], ["未包含", "正在构建 / 受保护 / 状态未知 / 不可清理的项目"]],
      notes: ["计划只包含生成时已选的可清理项目。执行前复核若发现项目正在构建或状态变化，只会跳过该项目，不会加入其他项目。"],
      meta: {},
    }));
  }
  function handleWtPlan(items, singleName) {
    if (!items.length) return;
    const bytes = M.sum(items, (i) => i.size);
    openPlan(M.makePlan({
      scope: "wt-build", title: singleName ? `清理 Worktree 构建产物 · ${singleName}` : `批量清理 Worktree 构建产物（${items.length} 个）`,
      dialogTitle: "确认清理构建产物", historyKind: singleName ? `Worktree 构建产物 · ${singleName}` : `Worktree 构建产物 · 批量（${items.length} 个）`,
      items, confirmLabel: `清理 ${items.length} 处构建产物`,
      alertHtml: `只清理已确认可再生的构建产物（<b>直接删除</b>，${M.fmt(bytes)}，立即释放，可重新编译）。<b>不会移除 Worktree 本体、源代码、分支、Git 注册关系或任何用户文件</b>；正在编译或无构建产物的 Worktree 不会进入计划。`,
      backRoute: "/dev/worktrees",
      summaryRows: [["Worktree 数量", String(items.length)], ["预计释放", `<b>${M.fmt(bytes)}</b>`], ["受影响内容", "仅构建产物目录（如 target/ 内已识别产物）"]],
      notes: ["移除 Worktree 是独立操作，不在本计划中；本计划不会改变 Worktree 列表中的分支与注册关系。"],
      meta: {},
    }));
  }
  function handleWtRemove(w) {
    const checks = [
      ["通过", "非主工作树", "主工作树不可移除"],
      ["通过", "分支已通过提交祖先关系确认集成", w.evidence ? w.evidence.text : "merge-base --is-ancestor 确认"],
      ["通过", "没有未提交修改、暂存区修改或未跟踪文件", "Git 状态检查通过"],
      ["通过", "没有受保护的本地文件（.env / 密钥 / 用户保护）", "受保护文件检查通过"],
      ["通过", "未锁定 · 非 Detached HEAD · Git 注册正常 · 目录未变化", ""],
      ["通过", "没有构建锁，且没有已确认活跃的任务", "MuxLayer 管理的会话为空"],
    ];
    if (w.needsExternalWarning) checks.push(["warn", "外部 Agent 状态无法确认", "无法确认其他工具（如 Cursor）是否正在该目录工作；请确认后再继续"]);
    openPlan(M.makePlan({
      scope: "worktree-remove", title: `移除 Worktree · ${w.name}（保留分支）`, dialogTitle: "移除 Worktree（保留分支）",
      historyKind: `Worktree 移除 · ${w.name}`, items: [{ key: "wt-remove:" + w.id, id: w.id, name: w.name, path: w.path, size: 0, action: "worktreeRemove", meta: { wtId: w.id } }],
      confirmLabel: "移除 Worktree（保留分支）", confirmDanger: true, alertTone: "warn",
      alertHtml: `将执行原生 <code>git worktree remove</code>（<b>不使用 --force</b>），并保留分支 <code>${esc(w.branch)}</code>。移除后工作目录不恢复（分支与提交保留，可重新创建工作树）；目录内的构建产物会随目录一起移除。本操作需要单独确认，不会批量执行。`,
      checkRows: checks,
      backRoute: "/dev/worktrees",
      summaryRows: [["Worktree", w.name + " · " + w.path], ["分支", w.branch + "（保留）"], ["合并状态", w.recommend.text]],
      warnings: w.needsExternalWarning ? ["无法确认外部 Agent 是否正在该目录工作（状态：无法确认）"] : [],
      notes: ["删除分支是独立的高级操作，不在本流程中，也不以清理磁盘为由默认删除分支。"],
      meta: {},
    }));
  }

  // ───────────────────────── Smart scan simulation ─────────────────────────
  function startSmartScan() {
    clearInterval(smartTimer);
    const ui = M.state.ui;
    ui.smartScan = { phase: "scanning", phaseText: "正在统计扫描范围…", entries: 0, candidates: 0, elapsedSec: 0, startedAt: Date.now(), p: 0 };
    M.state.sel.smart = {};
    render();
    const phases = [[0, "正在统计扫描范围…"], [8, "正在扫描应用缓存（~/Library/Caches）…"], [30, "正在检查已确认归属的日志…"], [50, "正在检查旧安装包与浏览器缓存…"], [68, "正在核对已卸载残留与保护规则…"], [85, "正在整理清理建议并去重…"]];
    smartTimer = setInterval(() => {
      const s = ui.smartScan; if (s.phase !== "scanning") { clearInterval(smartTimer); return; }
      s.p = Math.min(100, s.p + 8 + (s.p % 3));
      const p = Math.floor(s.p);
      for (const [th, txt] of phases) if (p >= th) s.phaseText = txt;
      s.elapsedSec = Math.max(1, Math.floor((Date.now() - s.startedAt) / 1000));
      s.entries = Math.min(M.state.data.smartScanMeta.entries, Math.floor((p / 100) * M.state.data.smartScanMeta.entries));
      s.candidates = M.state.demo === "empty" ? 0 : Math.floor((p / 100) * 7.24 * M.GB);
      if (p >= 100) {
        clearInterval(smartTimer);
        s.phase = "results"; s.entries = M.state.data.smartScanMeta.entries; s.elapsedSec = 1;
        if (s.candidates === 0 && M.state.demo !== "empty") s.candidates = Math.floor(7.24 * M.GB);
        M.state.settings.lastScanAt = M.now();
        M.state.sel.smart = M.state.demo === "empty" ? {} : M.smartDefaultSelection();
        render();
      } else if (M.state.route === "/smart") render();
    }, 100);
  }
  function cancelSmartScan() {
    clearInterval(smartTimer);
    M.state.ui.smartScan = { phase: "idle", entries: 0, candidates: 0, elapsedSec: 0, phaseText: "" };
    M.state.sel.smart = {};
    render(); toast("已取消扫描，未改动任何文件");
  }

  // ───────────────────────── Actions ─────────────────────────
  function clearDevFilters() { M.state.filters.dev = { q: "", eco: "all", status: "all", sort: "cleanable", onlyCleanable: false, onlyProtected: false }; }
  function applyProtectionToData(kind, value, add) {
    const st = M.state;
    const clean = (value || "").replace(/^~\//, "");
    if (!clean) return;
    st.data.projects.forEach((p) => {
      const hit = p.path === clean || p.path.startsWith(clean + "/") || p.path.replace(/^~\//, "") === clean;
      if (!hit) return;
      if (add) {
        p.protected = true; p.userProtected = true; p.status = "protected"; p.protectedReason = "用户保护（设置 › 保护规则）";
        p.eligible = false; p.r1Eligible = false;
        if (st.sel.dev[p.id]) delete st.sel.dev[p.id];
      } else if (p.userProtected) {
        p.protected = false; p.userProtected = false; p.status = "idle"; p.protectedReason = "";
        p.eligible = p.cleanable > 0; p.r1Eligible = p.eligible && p.eco === "Rust";
      }
    });
    st.data.worktrees.forEach((w) => {
      const hit = w.path === clean || w.path.startsWith(clean + "/");
      if (!hit) return;
      w.userProtected = add;
      if (add && st.sel.wt[w.id]) delete st.sel.wt[w.id];
      M.refreshWorktree(w);
    });
  }
  function handleAction(el, ev) {
    const st = M.state, a = el.getAttribute("data-action"), id = el.getAttribute("data-id") || "";
    switch (a) {
      case "nav-stub": toast(`原型仅演示清理中心；「${el.getAttribute("data-label") || ""}」入口未实现交互`); return;
      case "theme-toggle": st.theme = st.theme === "dark" ? "light" : "dark"; render(); return;
      case "dialog-close": closeDialog(); return;
      case "dialog-confirm-plan": {
        const plan = st.plan; if (!plan) return;
        const res = M.executePlan(plan.id, { simulateSkip: !!st.ui.simulateSkip });
        if (!res.ok) { toast(res.error === "PLAN_ALREADY_EXECUTED" ? "该计划已执行过，不会重复执行" : "计划已失效，请重新生成"); return; }
        st.ui.dialog = null; st.ui.simulateSkip = false; st.ui.preFocus = null;
        if (location.hash !== "#/result") { try { location.hash = "#/result"; } catch (e) { /* ignore */ } }
        render();
        return;
      }
      case "dialog-confirm-restore": {
        const res = M.restoreEntry(id);
        if (!res.ok) { st.ui.dialogError = res.error; renderDialog(); return; }
        st.ui.dialog = null; st.ui.dialogError = null; render(); toast("已恢复到原位置"); return;
      }
      case "dialog-confirm-purge": {
        const ids = (el.getAttribute("data-ids") || "").split(",").filter(Boolean);
        const res = M.purgeEntries(ids);
        st.ui.dialog = null; render();
        if (res.ok) { toast(`已永久删除 ${res.count} 项，释放 ${M.fmt(res.freed)}`); } else toast(res.error || "没有可清理的隔离项");
        return;
      }
      case "dialog-confirm-add-root": {
        document.querySelectorAll(".preset-root:checked").forEach((cb) => { if (!st.settings.devRoots.includes(cb.value)) st.settings.devRoots.push(cb.value); });
        st.ui.dialog = null; render(); toast("已添加开发目录（示意）"); return;
      }
      case "dialog-confirm-reset": st.ui.dialog = null; M.resetAll("default"); st.sel.dev = {}; render(); toast("已重置演示数据"); return;
      case "open-permissions": openDialog({ type: "permissions" }); return;
      case "open-system-settings": closeDialog(); toast("原型：这里会打开 系统设置 › 隐私与安全性 › 完全磁盘访问权限"); return;
      case "open-in-finder": toast("原型：在 Finder 中显示（示意，不执行真实操作）"); return;
      case "smart-scan-start": startSmartScan(); return;
      case "smart-scan-cancel": cancelSmartScan(); return;
      case "smart-open-plan": handleSmartOpenPlan(); return;
      case "dev-add-root": openDialog({ type: "add-root" }); return;
      case "dev-remove-root": st.settings.devRoots = st.settings.devRoots.filter((r) => r !== id); render(); toast(`已移除开发目录 ${id}`); return;
      case "dev-rescan": {
        if (st.ui.devScanning) return;
        st.ui.devScanning = true; render();
        clearTimeout(devTimer);
        devTimer = setTimeout(() => { st.ui.devScanning = false; st.ui.devScanAt = M.now(); st.settings.lastScanAt = M.now(); render(); toast("开发目录扫描完成（示意）：项目列表已刷新"); }, 650);
        return;
      }
      case "dev-toggle-cleanable": st.filters.dev.onlyCleanable = !st.filters.dev.onlyCleanable; render(); return;
      case "dev-toggle-protected": st.filters.dev.onlyProtected = !st.filters.dev.onlyProtected; render(); return;
      case "dev-clear-filters": clearDevFilters(); st.ui.focusId = "dev-q"; render(); return;
      case "dev-open-project": st.ui.projectSel = id; render(); return;
      case "close-inspector": st.ui.projectSel = null; st.ui.appSel = null; st.ui.wtSel = null; st.ui.historySel = null; render(); return;
      case "dev-open-rust": {
        const p = st.data.projects.find((x) => x.id === id); if (!p || !p.rustScenario) { toast("该项目没有可分析的 Rust 构建产物"); return; }
        st.ui.rustScenario = p.rustScenario; st.ui.rustMode = "light"; st.ui.projectSel = null; M.rustResetSelection("light"); go("/dev/rust"); return;
      }
      case "dev-toggle-select": { const p = st.data.projects.find((x) => x.id === id); if (!p || !M.devEligible(p)) return; if (st.sel.dev[id]) delete st.sel.dev[id]; else st.sel.dev[id] = true; render(); return; }
      case "dev-protect": {
        const p = st.data.projects.find((x) => x.id === id); if (!p) return;
        st.data.protections.push({ id: "user-" + M.uid("p"), kind: "路径", value: p.path, note: "项目保护", builtin: false });
        applyProtectionToData("路径", p.path, true); st.ui.projectSel = null; render(); toast(`已永久保护 ${p.name}`); return;
      }
      case "dev-show-hidden": clearDevFilters(); render(); return;
      case "dev-deselect-hidden": { const visible = new Set(M.devFilteredProjects().map((p) => p.id)); Object.keys(st.sel.dev).forEach((k) => { if (!visible.has(k)) delete st.sel.dev[k]; }); render(); return; }
      case "dev-batch-protect": {
        const sel = st.data.projects.filter((p) => M.devEligible(p) && st.sel.dev[p.id]);
        if (!sel.length) return;
        sel.forEach((p) => {
          st.data.protections.push({ id: "user-" + M.uid("p"), kind: "路径", value: p.path, note: "批量保护", builtin: false });
          applyProtectionToData("路径", p.path, true); delete st.sel.dev[p.id];
        });
        st.ui.projectSel = null; render(); toast(`已保护 ${sel.length} 个项目`); return;
      }
      case "dev-clear-sel": st.sel.dev = {}; render(); return;
      case "dev-open-plan": handleDevOpenPlan(); return;
      case "rust-mode": st.ui.rustMode = id; M.rustResetSelection(id); render(); return;
      case "rust-select-all": M.rustSelectableRows().forEach((r) => { st.sel.rust[r.id] = true; }); render(); return;
      case "rust-clear": st.sel.rust = {}; render(); return;
      case "rust-open-plan": handleRustOpenPlan(); return;
      case "wt-open": st.ui.wtSel = id; render(); return;
      case "wt-toggle-repo": st.ui.wtCollapsed[id] = !st.ui.wtCollapsed[id]; render(); return;
      case "wt-expand-all": st.ui.wtCollapsed = {}; render(); return;
      case "wt-collapse-all": { const c = {}; M.wtRepos().forEach((r) => { c[r] = true; }); st.ui.wtCollapsed = c; render(); return; }
      case "wt-open-build-plan": { const w = st.data.worktrees.find((x) => x.id === id); if (!w || !w.buildEligible) return; handleWtPlan([{ key: "wt:" + w.id, id: w.id, name: w.name, path: w.path, size: w.buildCleanable, action: "worktreeBuild", meta: { wtId: w.id, kind: "build" } }], w.name); return; }
      case "wt-open-remove": {
        if (st.protoMode === "r1") return;
        const w = st.data.worktrees.find((x) => x.id === id); if (!w || !w.removable) return;
        handleWtRemove(w); return;
      }
      case "wt-open-prune": {
        if (st.protoMode === "r1") return;
        const w = st.data.worktrees.find((x) => x.id === id); if (!w || !w.prunable) return;
        openPlan(M.makePlan({ scope: "prune-record", title: `清理失效 Worktree 注册记录 · ${w.name}`, dialogTitle: "清理失效注册记录", historyKind: `Worktree 失效记录 · ${w.name}`,
          items: [{ key: "prune:" + w.id, id: w.id, name: w.name, path: w.path, size: 0, action: "pruneRecord", meta: { wtId: w.id } }], confirmLabel: "清理注册记录", alertTone: "info",
          alertHtml: "只执行 <code>git worktree prune</code> 语义的失效记录清理：该目录已不存在，仅移除 Git 中的注册记录；<b>不会删除任何现存目录</b>。", backRoute: "/dev/worktrees", meta: {} }));
        return;
      }
      case "wt-locate-protected": { const w = st.data.worktrees.find((x) => x.id === id); if (!w) return; toast(`受保护文件位置：${w.path}/（${w.ignored.filter((i) => i.kind === "protected").map((i) => i.name).join("、")}）— 原型示意，不会移动或删除`); return; }
      case "wt-recheck": toast("已重新检查状态（原型示意）；执行前仍会再次复核，确认不会扩大范围"); return;
      case "wt-show-hidden": st.filters.wt.q = ""; st.filters.wt.status = "all"; render(); return;
      case "wt-deselect-hidden": { const vis = new Set(Object.values(M.wtVisible()).flat().map((w) => w.id)); Object.keys(st.sel.wt).forEach((k) => { if (!vis.has(k)) delete st.sel.wt[k]; }); render(); return; }
      case "wt-clear-sel": st.sel.wt = {}; render(); return;
      case "wt-open-plan": handleWtPlan(M.wtPlanItems()); return;
      case "apps-tab": st.filters.apps.tab = id; st.ui.appSel = null; render(); return;
      case "apps-open": st.ui.appSel = id; render(); return;
      case "app-mode": { const app = st.data.apps.find((x) => x.id === st.ui.appSel); if (!app) return; M.appSetMode(app, id); render(); return; }
      case "app-open-official": { const app = st.data.apps.find((x) => x.id === id); toast(app ? `原型：将打开并引导使用 ${app.name} 官方卸载程序；删除应用本体不代表驱动/系统扩展已卸载` : "官方卸载程序"); return; }
      case "app-protect": { const app = st.data.apps.find((x) => x.id === id); if (!app) return; if (app.system || app.self || app.protected) return; app.protected = true; app.protectedReason = "用户保护应用"; app.batchEligible = false; app.statusTag = "受保护"; st.data.protections.push({ id: "user-" + M.uid("a"), kind: "应用", value: app.name, note: "应用保护", builtin: false }); delete st.sel.appsBatch[id]; render(); toast(`已保护应用 ${app.name}`); return; }
      case "app-open-plan": {
        const app = st.data.apps.find((x) => x.id === st.ui.appSel); if (!app) return;
        const items = M.appPlanItems(app); if (!items.length) return;
        const stats = M.appSelStats(app), mode = M.appMode(app);
        const bundle = stats.bundleSelected;
        const modeLabel = { normal: "普通卸载", depth: "深度卸载", custom: "自定义卸载" }[mode];
        const notes = ["未勾选的个人数据（偏好设置、沙盒容器、Application Support、聊天记录等）将保留；钥匙串条目永不触碰。", "系统级项目（如 LaunchDaemons / PrivilegedHelperTools）需要管理员权限，将跳过并说明。"];
        if (app.official) notes.push("检测到官方卸载程序：移除应用本体不代表驱动/系统扩展已卸载，请确认官方卸载流程已完成。");
        if (app.sharedKey) notes.push(`共享容器 ${app.sharedKey} 由系统保护，不会删除。`);
        const warnings = [];
        if (!bundle) warnings.push("未选择应用本体：本次只会清理相关文件，不会卸载应用。");
        openPlan(M.makePlan({
          scope: "app", title: bundle ? `卸载 ${app.name}` : `清理 ${app.name} 的相关文件`, dialogTitle: bundle ? `${modeLabel}确认 · ${app.name}` : `清理相关文件 · ${app.name}`,
          historyKind: bundle ? `应用卸载 · ${app.name}` : `清理应用相关文件 · ${app.name}`, items, confirmLabel: bundle ? (mode === "depth" ? "深度卸载所选项目" : "卸载选中项") : "清理所选文件",
          alertHtml: bundle ? `选中的内容将<b>移入隔离区</b>（仍占用磁盘空间，清空隔离区后才释放）；可恢复。` : `未选择应用本体：选中的关联文件将<b>移入隔离区</b>，不会卸载应用（可恢复）。`,
          backRoute: "/apps", notes, warnings,
          summaryRows: [["应用", app.name + " · " + app.ver], ["卸载模式", modeLabel], ["合计", `${stats.count} 项 · <b>${M.fmt(stats.bytes)}</b>`], ["放入位置", "隔离区（未释放，可恢复）"]],
          meta: {},
        }));
        return;
      }
      case "apps-batch-open-plan": {
        const batch = M.appsBatchStats(); if (!batch.items.length) return;
        const notes = [`应用本体与缓存/日志将<b>移入隔离区</b>（未释放空间）；清空隔离区后才释放。`, "个人数据（偏好设置、沙盒容器、Application Support、用户数据）默认保留；钥匙串永不触碰。", `正在运行（${batch.skipRunning} 个）、受保护（${batch.skipProtected} 个）、需官方卸载（${batch.skipOfficial} 个）的应用不会进入本次计划。`];
        if (batch.sharedWarn.length) notes.push(`检测到共享数据：${batch.sharedWarn.join("、")} — 禁止删除，多个应用不会重复清理同一共享项。`);
        openPlan(M.makePlan({
          scope: "app-batch", title: `批量卸载 ${batch.count} 个应用`, dialogTitle: "批量卸载确认", historyKind: `批量卸载 · ${batch.count} 个应用`,
          items: batch.items, confirmLabel: `移入隔离区并卸载（${batch.count} 个应用）`, alertHtml: `将把 ${batch.count} 个应用的应用本体与默认勾选的缓存/日志（共 ${batch.items.length} 项，<b>${M.fmt(batch.bytes)}</b>）<b>移入隔离区</b>。不会处理个人数据与共享容器；未完成项会保持原样。`,
          backRoute: "/apps", notes, warnings: [], summaryRows: [["已选应用", `${batch.count} 个`], ["清理项", `${batch.items.length} 项`], ["移入隔离区", `<b>${M.fmt(batch.bytes)}</b>`]],
          meta: {},
        }));
        return;
      }
      case "apps-batch-clear": st.sel.appsBatch = {}; render(); return;
      case "apps-clear-filters": st.filters.apps.q = ""; st.filters.apps.type = "all"; st.filters.apps.sort = "size"; render(); return;
      case "apps-deselect-hidden": { const vis = new Set(M.appsList("installed").map((x) => x.id)); Object.keys(st.sel.appsBatch).forEach((k) => { if (!vis.has(k)) delete st.sel.appsBatch[k]; }); render(); return; }
      case "leftover-clear-sel": st.sel.leftover = {}; render(); return;
      case "leftover-open-plan": {
        const items = []; st.data.leftovers.forEach((l) => items.push(...M.leftoverPlanItems(l)));
        if (!items.length) return;
        openPlan(M.makePlan({ scope: "leftover", title: `清理已卸载软件残留（${items.length} 项）`, dialogTitle: "清理已卸载残留", historyKind: "已卸载残留 · 移入隔离区", items, confirmLabel: `移入隔离区（${items.length} 项）`, alertHtml: "选中的残留将<b>移入隔离区</b>（未释放空间，可恢复）；启发式项请确认确属已卸载应用。", backRoute: "/apps", notes: ["精确 Bundle ID 项与名称启发式项均需用户手动勾选；不会默认清理。"], meta: {} }));
        return;
      }
      case "disk-drill": {
        const idx = Number(id), cur = M.diskNodeAt(st.ui.diskPath).node;
        const child = cur.children && cur.children[idx];
        if (!child) return;
        if (child.children) { st.ui.diskPath = st.ui.diskPath.concat([idx]); render(); }
        else toast(`${child.name}：无子目录（${child.size == null ? "无法访问" : M.fmt(child.size)}）`);
        return;
      }
      case "disk-crumb": st.ui.diskPath = st.ui.diskPath.slice(0, Number(id)); render(); return;
      case "disk-kind": st.ui.diskKind = id; render(); return;
      case "disk-view": st.ui.diskView = id; render(); return;
      case "disk-rescan": toast("正在重新扫描当前目录（原型示意）"); return;
      case "disk-open-finder": toast("原型：在 Finder 中显示（示意）"); return;
      case "disk-clean-entry": {
        const kind = el.getAttribute("data-kind");
        if (kind === "dev") { go("/dev"); return; }
        if (kind === "cache") { go("/smart"); return; }
        if (kind === "app") { go("/apps"); return; }
        if (kind === "personal") { go("/disk/large"); return; }
        if (kind === "system" || kind === "unreachable") { toast("系统目录不提供清理入口（不自动处理）"); return; }
        toast("该目录对应清理能力在后续阶段提供");
        return;
      }
      case "large-protect": { const lf = st.data.largeFiles.find((x) => x.id === id); if (!lf) return; lf.protected = true; lf.tag = "用户保护"; lf.tone = "bad"; delete st.sel.large[id]; render(); toast("已保护该文件，不再可选择"); return; }
      case "large-clear-sel": st.sel.large = {}; render(); return;
      case "large-open-plan": {
        const items = M.largePlanItems(); if (!items.length) return;
        openPlan(M.makePlan({ scope: "large", title: "将大文件移入隔离区", dialogTitle: "将文件移入隔离区", historyKind: "大文件 · 移入隔离区", items, confirmLabel: `移入隔离区（${items.length} 个文件）`, alertHtml: "大文件可能是工作成果或个人资料。选中的文件将<b>移入隔离区</b>（仍占用空间；清空隔离区后才释放），可恢复。", backRoute: "/disk/large", notes: ["大文件不等于垃圾文件；未选中的文件保持不变。"], meta: {} }));
        return;
      }
      case "dup-select-all": { st.data.dupGroups.forEach((g) => { M.dupRemovable(g).forEach((c) => { st.sel.dupSel[c.id] = true; }); }); render(); return; }
      case "dup-clear": st.sel.dupSel = {}; render(); return;
      case "dup-open-plan": {
        const items = M.dupPlanItems(); if (!items.length) return;
        openPlan(M.makePlan({ scope: "dup", title: "将重复文件副本移入隔离区", dialogTitle: "将重复副本移入隔离区", historyKind: "重复文件 · 移入隔离区", items, confirmLabel: `移入隔离区（${items.length} 份副本）`, alertHtml: `每组保留的副本不会被选中；选中的副本将<b>移入隔离区</b>（未释放空间，可恢复）。执行前会再次校验文件身份与内容摘要。`, backRoute: "/disk/duplicates", warnings: ["APFS 克隆/硬链接共享可能使实际释放少于估算；硬链接不计为重复文件。"], meta: {} }));
        return;
      }
      case "history-open": st.ui.historySel = id; render(); return;
      case "result-history": go("/history"); st.ui.historySel = id; render(); return;
      case "result-finish": go(el.getAttribute("data-back") || (st.protoMode === "r1" ? "/dev" : "/smart")); return;
      case "q-restore": openDialog({ type: "restore", id }); return;
      case "q-purge": openDialog({ type: "purge-single", id }); return;
      case "q-clear-all": openDialog({ type: "purge-all" }); return;
      case "settings-tab": st.ui.settingsTab = id; render(); return;
      case "set-autopurge": st.settings.autoPurgeDays = id === "never" ? 0 : Number(id); render(); toast(id === "never" ? "隔离区自动清除：永不（默认）" : `隔离区将在 ${id} 天后自动清除（原型示意）`); return;
      case "prot-add": {
        const kind = ($("prot-kind") || {}).value || "路径"; const value = (($("prot-value") || {}).value || "").trim(); const note = (($("prot-note") || {}).value || "").trim();
        if (!value) { toast("请输入要保护的路径或模式"); return; }
        if (st.data.protections.some((p) => p.kind === kind && p.value === value)) { toast("该保护项已存在"); return; }
        st.data.protections.push({ id: "user-" + M.uid("prot"), kind, value, note: note || "用户添加", builtin: false });
        if (kind === "路径") applyProtectionToData(kind, value, true);
        render(); toast("已添加保护项（下一次扫描与执行复核立即生效）"); return;
      }
      case "prot-remove": {
        const p = st.data.protections.find((x) => x.id === id); if (!p || p.builtin) return;
        st.data.protections = st.data.protections.filter((x) => x.id !== id);
        if (p.kind === "路径") applyProtectionToData(p.kind, p.value, false);
        render(); toast("已移除用户保护项"); return;
      }
      case "settings-remove-root": st.settings.devRoots = st.settings.devRoots.filter((r) => r !== id); render(); return;
      case "settings-add-root": { const sel = $("root-preset"); if (sel && sel.value && !st.settings.devRoots.includes(sel.value)) { st.settings.devRoots.push(sel.value); render(); toast("已添加开发目录（示意）"); } return; }
      case "settings-add-excl": { const v = (($("excl-input") || {}).value || "").trim(); if (!v) { toast("请输入要排除的路径"); return; } if (!st.settings.excludedPaths.includes(v)) st.settings.excludedPaths.push(v); render(); toast("已排除该目录"); return; }
      case "settings-remove-excl": st.settings.excludedPaths = st.settings.excludedPaths.filter((x) => x !== id); render(); return;
      case "reset-demo": openDialog({ type: "reset" }); return;
      case "diskbasic-project": go("/dev"); st.ui.projectSel = id; render(); return;
      case "diskbasic-clean": { const p = st.data.projects.find((x) => x.id === id); if (!p) return; st.ui.projectSel = id; st.ui.rustScenario = p.rustScenario || st.ui.rustScenario; st.ui.rustMode = "light"; M.rustResetSelection("light"); go("/dev/rust"); return; }
      default: return;
    }
  }

  // ───────────────────────── Events ─────────────────────────
  document.addEventListener("click", (ev) => {
    const goEl = ev.target.closest("[data-go]");
    if (goEl && !ev.target.closest("input,select,textarea")) { ev.preventDefault(); go(goEl.getAttribute("data-go")); return; }
    const actEl = ev.target.closest("[data-action]");
    if (!actEl) return;
    if (ev.target.closest("input,select,textarea,label") && (actEl.tagName === "TR" || actEl.classList.contains("item-row") || actEl.classList.contains("panel-row"))) return;
    handleAction(actEl, ev);
  });
  document.addEventListener("change", (ev) => {
    const el = ev.target, st = M.state;
    if (el.id === "proto-mode") {
      const mode = el.value; clearInterval(smartTimer); clearTimeout(devTimer);
      M.state.protoMode = mode; M.resetAll("default"); st.protoMode = mode; st.route = mode === "r1" ? "/dev" : "/smart"; st.ui.rustMode = "light";
      location.hash = "#" + st.route; render();
      toast(mode === "r1" ? "已切换到 R1 实施原型视图（仅显示 R1 范围）" : "已切换到完整产品原型视图");
      return;
    }
    if (el.id === "demo-state") { st.demo = el.value; render(); toast(`已切换演示状态：${{ normal: "正常", partial: "部分失败", permission: "权限受限", empty: "无结果" }[st.demo]}`); return; }
    if (el.getAttribute("data-change")) {
      const k = el.getAttribute("data-change"), v = el.value;
      switch (k) {
        case "dev-eco": st.filters.dev.eco = v; render(); break;
        case "dev-status": st.filters.dev.status = v; render(); break;
        case "dev-sort": st.filters.dev.sort = v; render(); break;
        case "wt-status": st.filters.wt.status = v; render(); break;
        case "wt-sort": st.filters.wt.sort = v; render(); break;
        case "rust-scenario": st.ui.rustScenario = v; M.rustResetSelection(M.rustMode()); render(); break;
        case "apps-type": st.filters.apps.type = v; render(); break;
        case "apps-sort": st.filters.apps.sort = v; render(); break;
        case "large-type": st.filters.large.type = v; render(); break;
        case "large-sort": st.filters.large.sort = v; render(); break;
        case "data-scale": { const p = st.protoMode, r = st.route, t = st.theme; M.resetAll(v); st.protoMode = p; st.route = r; st.theme = t; M.routeAllowed(r, p) || (st.route = p === "r1" ? "/dev" : "/smart"); render(); toast(`原型数据规模已切换：${({ default: "默认示意数据", "100": "100 个项目", "500": "500 个项目", "300": "300 个应用", "100wt": "100 个 Worktree" })[v] || v}`); break; }
        case "set-keep-days": { const n = Math.max(1, Math.min(30, Number(v) || 7)); st.settings.keepDays = n; render(); break; }
        case "set-concurrency": st.settings.scanConcurrency = Number(v) || 2; render(); break;
        case "simulate-skip": st.ui.simulateSkip = el.checked; break;
        case "dev-select-all-visible": { const vis = M.devFilteredProjects().filter((p) => M.devEligible(p)); vis.forEach((p) => { if (el.checked) st.sel.dev[p.id] = true; else delete st.sel.dev[p.id]; }); render(); break; }
        case "apps-select-all": { const vis = M.appsList("installed").filter(M.appsBatchEligible); vis.forEach((x) => { if (el.checked) st.sel.appsBatch[x.id] = true; else delete st.sel.appsBatch[x.id]; }); render(); break; }
        default: break;
      }
      return;
    }
    const c = el.getAttribute("data-check");
    if (!c) return;
    switch (c) {
      case "smart-item": { const it = st.smartInit.find((x) => x.id === el.dataset.id); if (!it || !M.smartEligible(it)) { el.checked = !el.checked; return; } st.sel.smart[it.id] = el.checked; render(); break; }
      case "smart-group": { const g = el.dataset.id; st.smartInit.forEach((it) => { if (M.smartEligible(it) && it.group === g) { if (el.checked) st.sel.smart[it.id] = true; else delete st.sel.smart[it.id]; } }); render(); break; }
      case "dev-item": { const p = st.data.projects.find((x) => x.id === el.dataset.id); if (!p || !M.devEligible(p)) { el.checked = !el.checked; return; } if (el.checked) st.sel.dev[p.id] = true; else delete st.sel.dev[p.id]; render(); break; }
      case "rust-item": { const sc = M.rustScenario(), mode = M.rustMode(); const row = sc.rows.find((r) => r.id === el.dataset.id); if (!row || !M.rustRowInfo(row, mode, sc).selectable) { el.checked = !el.checked; return; } if (el.checked) st.sel.rust[row.id] = true; else delete st.sel.rust[row.id]; render(); break; }
      case "wt-item": { const w = st.data.worktrees.find((x) => x.id === el.dataset.id); if (!w || !w.buildEligible) { el.checked = !el.checked; return; } if (el.checked) st.sel.wt[w.id] = true; else delete st.sel.wt[w.id]; render(); break; }
      case "wt-repo": { const repo = el.dataset.id; M.wtActive().forEach((w) => { if (w.repo === repo && w.buildEligible) { if (el.checked) st.sel.wt[w.id] = true; else delete st.sel.wt[w.id]; } }); render(); break; }
      case "app-item": {
        const app = st.data.apps.find((x) => x.id === st.ui.appSel); if (!app) return;
        const it = app.sections.flatMap((s) => s.items).find((x) => x.id === el.dataset.id); if (!it || !M.appItemAllowed(app, it)) { el.checked = !el.checked; return; }
        M.appEnsure(app); st.sel.appItems[app.id][it.id] = el.checked; render(); break;
      }
      case "apps-batch": { const app = st.data.apps.find((x) => x.id === el.dataset.id); if (!app || !M.appsBatchEligible(app)) { el.checked = !el.checked; return; } if (el.checked) st.sel.appsBatch[app.id] = true; else delete st.sel.appsBatch[app.id]; render(); break; }
      case "leftover-item": { if (el.checked) st.sel.leftover[el.dataset.id] = true; else delete st.sel.leftover[el.dataset.id]; render(); break; }
      case "large-item": { const lf = st.data.largeFiles.find((x) => x.id === el.dataset.id); if (!lf || lf.protected) { el.checked = false; return; } if (el.checked) st.sel.large[lf.id] = true; else delete st.sel.large[lf.id]; render(); break; }
      case "dup-keep": {
        const gid = el.dataset.group, idx = Number(el.dataset.idx), g = st.data.dupGroups.find((x) => x.id === gid);
        if (!g || !g.copies[idx] || g.copies[idx].protected || g.hardlink) { render(); return; }
        st.sel.dupKeep[gid] = idx; delete st.sel.dupSel[g.copies[idx].id]; render(); break;
      }
      case "dup-sel": { if (el.checked) st.sel.dupSel[el.dataset.id] = true; else delete st.sel.dupSel[el.dataset.id]; render(); break; }
      default: break;
    }
  });
  document.addEventListener("input", (ev) => {
    const el = ev.target, st = M.state;
    const key = el.getAttribute("data-input");
    if (!key) return;
    if (key === "dev-q") { st.filters.dev.q = el.value; st.ui.focusId = "dev-q"; render(); }
    else if (key === "wt-q") { st.filters.wt.q = el.value; st.ui.focusId = "wt-q"; render(); }
    else if (key === "apps-q") { st.filters.apps.q = el.value; st.ui.focusId = "apps-q"; render(); }
  });
  document.addEventListener("keydown", (ev) => {
    const st = M.state, dlg = st.ui.dialog;
    if (ev.key === "Escape" && dlg) { ev.preventDefault(); closeDialog(); return; }
    if (ev.key === "Tab" && dlg) {
      const root = $("overlay-root"), d = root && root.querySelector(".dialog"); if (!d) return;
      const list = Array.from(d.querySelectorAll('button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])')).filter((x) => x.offsetParent !== null);
      if (!list.length) return;
      const first = list[0], last = list[list.length - 1];
      if (ev.shiftKey && (document.activeElement === first || !d.contains(document.activeElement))) { ev.preventDefault(); last.focus(); }
      else if (!ev.shiftKey && (document.activeElement === last || !d.contains(document.activeElement))) { ev.preventDefault(); first.focus(); }
      return;
    }
    if ((ev.key === "Enter" || ev.key === " ") && !dlg) {
      const t = ev.target;
      if (t && t.getAttribute && t.getAttribute("tabindex") === "0" && t.getAttribute("data-action") && t.tagName !== "BUTTON" && t.tagName !== "INPUT" && t.tagName !== "SELECT") {
        ev.preventDefault(); handleAction(t, ev);
      }
    }
  });
  window.addEventListener("hashchange", () => {
    const p = parseHash();
    if (!p) return;
    if (M.state.route === p) return;
    M.state.ui.projectSel = null; M.state.ui.wtSel = null; M.state.ui.appSel = null; M.state.ui.historySel = null; M.state.ui.dialog = null; M.state.plan = null;
    M.state.route = p; render();
  });

  // ───────────────────────── Treemap ─────────────────────────
  function drawTreemap(el) {
    const { node } = M.diskNodeAt(M.state.ui.diskPath);
    const kids = M.diskChildren(node).filter((k) => typeof k.size === "number" && k.size > 0);
    if (!kids.length) { el.innerHTML = `<div class="empty" style="padding:24px">此目录没有可显示的块</div>`; return; }
    const W = el.clientWidth || 800, H = el.clientHeight || 300;
    const rects = [];
    (function layout(items, x, y, w, h) {
      if (!items.length || w < 2 || h < 2) return;
      if (items.length === 1) { rects.push({ item: items[0], x, y, w, h }); return; }
      const total = M.sum(items, (i) => i.size) || 1;
      let cut = 1, acc = items[0].size;
      for (let i = 1; i < items.length - 1; i++) { if (Math.abs(acc + items[i].size - total / 2) < Math.abs(acc - total / 2)) { acc += items[i].size; cut = i + 1; } else break; }
      const A = items.slice(0, cut), B = items.slice(cut), frac = acc / total;
      if (w >= h) { layout(A, x, y, w * frac, h); layout(B, x + w * frac, y, w * (1 - frac), h); }
      else { layout(A, x, y, w, h * frac); layout(B, x, y + h * frac, w, h * (1 - frac)); }
    })(kids, 1, 1, W - 2, H - 2);
    el.innerHTML = "";
    rects.forEach((r, i) => {
      const div = document.createElement("div");
      div.className = `tm-rect tm-${Math.min(4, i)}`;
      div.style.left = r.x + "px"; div.style.top = r.y + "px"; div.style.width = Math.max(0, r.w - 2) + "px"; div.style.height = Math.max(0, r.h - 2) + "px";
      div.setAttribute("data-action", "disk-drill"); div.setAttribute("data-id", String(r.item.origIndex));
      div.setAttribute("title", `${r.item.name} · ${M.fmt(r.item.size)}（${M.pct(r.item.size, node.size)}%）`);
      div.innerHTML = `<div class="tm-name">${esc(r.item.name)}</div>${r.h > 34 && r.w > 64 ? `<div class="tm-size">${M.fmt(r.item.size)}</div>` : ""}`;
      el.appendChild(div);
    });
  }

  // ───────────────────────── Boot ─────────────────────────
  const params = new URLSearchParams(location.search);
  const mode = params.get("mode") === "r1" ? "r1" : "full";
  M.init(mode);
  const initHash = parseHash();
  if (initHash && M.routeAllowed(initHash, mode)) M.state.route = initHash; else M.state.route = mode === "r1" ? "/dev" : "/smart";
  if (!location.hash) { try { history.replaceState(null, "", "#" + M.state.route); } catch (e) { location.hash = "#" + M.state.route; } }
  document.documentElement.setAttribute("data-theme", M.state.theme);
  if (M.state.ui.rustMode === "light") M.rustResetSelection("light");
  window.addEventListener("resize", () => { clearTimeout(window.__rz); window.__rz = setTimeout(() => { if (!M.state.ui.dialog) render(); }, 120); });
  render();
  window.__cleanupProto = { M, UI, V, go, render, openDialog, closeDialog };
})();