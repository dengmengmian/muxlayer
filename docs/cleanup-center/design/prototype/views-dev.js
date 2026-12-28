/* 开发清理相关视图：项目列表、Rust 构建产物、Git Worktree、全局缓存、Agent 遗留 */
(function () {
  "use strict";
  const M = window.M, UI = window.UI;

  // ═══════════════════════ 开发清理 · 项目列表 ═══════════════════════
  function DevView() {
    const st = M.state, ui = st.ui, f = st.filters.dev, r1 = st.protoMode === "r1";
    const filtered = M.devFilteredProjects();
    const stats = M.devStats();
    const roots = st.settings.devRoots;
    const allRootProjects = M.devRootProjects();
    const totalAll = M.sum(allRootProjects, (p) => p.total);
    const cleanableAll = M.sum(allRootProjects.filter((p) => M.devEligible(p)), (p) => p.cleanable);
    const buildingN = allRootProjects.filter((p) => p.status === "building").length;
    const activeN = allRootProjects.filter((p) => p.status === "active").length;
    const protectedN = allRootProjects.filter((p) => p.status === "protected").length;
    const scanAt = ui.devScanAt || st.settings.lastScanAt || "尚未扫描";
    const showOpt = !ui.projectSel || window.innerWidth <= 1120;
    const anyFilter = f.q || f.eco !== "all" || f.status !== "all" || f.onlyCleanable || f.onlyProtected || f.sort !== "cleanable";

    const rootChips = roots.map((r) => `<span class="chip"><span class="mono">${M.esc(r)}</span><button type="button" data-action="dev-remove-root" data-id="${M.esc(r)}" aria-label="移除开发目录 ${M.esc(r)}">${UI.ic("x")}</button></span>`).join("");
    const exclCount = (st.settings.excludedPaths || []).length;

    const rowsHtml = filtered.map((p) => {
      const info = M.STATUS_LABEL[p.status] || p.status;
      const canSel = M.devEligible(p);
      const sel = canSel && !!st.sel.dev[p.id];
      const statusTone = p.status === "building" ? "warn" : p.status === "protected" ? "bad" : p.status === "unknown" ? "warn" : p.status === "active" ? "live" : "neutral";
      let cleanCell = p.cleanable > 0 ? `<span style="font-weight:600">${M.fmt(p.cleanable)}</span>` : `<span class="muted">—</span>`;
      if (!canSel && p.cleanable > 0) {
        const reason = r1 && p.eco !== "Rust" ? "后续阶段" : p.status === "building" ? "正在构建，暂缓" : p.status === "protected" ? "受保护" : p.status === "unknown" ? "状态未知" : "暂不可清理";
        cleanCell += ` <span class="tag outline">${M.esc(reason)}</span>`;
      }
      let cbTitle = canSel ? "选择该项目批量清理构建缓存" : (r1 && p.eco !== "Rust" ? "R1 仅支持 Rust 项目批量清理" : (p.protectedReason || { building: "正在构建，暂不可清理", protected: "受保护项目", unknown: "构建状态未知", clean: "没有可清理内容" }[p.status] || "不可清理"));
      const pathClass = p.path.length > 34 ? " ellipsis" : "";
      return `<tr tabindex="0" role="button" data-action="dev-open-project" data-id="${p.id}" class="${ui.projectSel === p.id ? "selected" : ""}" aria-label="查看项目 ${M.esc(p.name)}">
        <td class="checkcell"><input type="checkbox" class="cb" data-check="dev-item" data-id="${p.id}" ${sel ? "checked" : ""} ${canSel ? "" : "disabled"} title="${M.esc(cbTitle)}" aria-label="选择项目 ${M.esc(p.name)}" /></td>
        <td><div class="namecell"><div class="grow"><div class="fw5 ellipsis" title="${M.esc(p.name)}">${M.esc(p.name)}</div><div class="sub mono${pathClass}" title="${M.esc(p.path)}">${M.esc(p.path)}</div></div></div></td>
        <td><span class="tag outline">${M.esc(p.eco)}</span>${p.targetKind === "workspace" ? ` <span class="tag neutral">Workspace</span>` : ""}${p.targetKind === "custom-target" || p.targetKind === "custom-builddir" ? ` <span class="tag neutral">自定义目录</span>` : ""}</td>
        <td class="right fw5">${M.fmt(p.total)}</td>
        ${showOpt ? `<td class="right secondary">${M.fmt(p.components.build)}</td>` : ""}
        <td class="right">${cleanCell}</td>
        ${showOpt ? `<td class="secondary">${M.esc(p.activity)}</td>` : ""}
        <td><span class="row-inline"><span class="dot ${statusTone}"></span>${M.esc(info)}</span>${(p.protected || p.status === "protected") && p.protectedReason ? `<div class="sub muted">${M.esc(p.protectedReason)}</div>` : ""}${p.cleanedAt ? `<div class="sub muted">已清理 ${M.esc(p.cleanedAt)}</div>` : ""}</td>
      </tr>`;
    }).join("");

    let hiddenNotice = "";
    if (stats.hiddenCount > 0) {
      hiddenNotice = UI.notice("info", "info", `另有 <b>${stats.hiddenCount}</b> 个已选项目被当前筛选隐藏（合计 <b>${M.fmt(stats.hiddenBytes)}</b>）；它们仍会进入清理计划。`, `<button class="btn btn-sm" data-action="dev-show-hidden">查看隐藏选择</button><button class="btn btn-sm" data-action="dev-deselect-hidden">取消隐藏选择</button>`);
    }
    const hiddenRootNotice = roots.length === 0 ? UI.empty("尚未配置开发根目录", "请添加一个或多个开发目录，MuxLayer 只会扫描你明确选择的目录。", `<button class="btn-primary" data-action="dev-add-root">${UI.ic("folder")}添加开发目录</button>`) : "";
    const main = `
      <div class="view-main">
        <div class="view-scroll" data-scroll="dev">
          <div class="page-head">
            <div>
              <h1>开发清理</h1>
              <p>${r1 ? "R1 实施范围：多项目扫描、占用排序、Rust 增量缓存清理与 Worktree 只读分析。" : "扫描你的开发目录，按占用与可清理空间排序；支持多项目批量生成清理计划。不会扫描未配置的目录。"}</p>
            </div>
            <div class="actions">
              <button class="btn" data-action="dev-add-root">${UI.ic("folder")}添加开发目录</button>
              <button class="btn" data-action="dev-rescan" ${ui.devScanning ? "disabled" : ""}>${UI.ic("refresh")}${ui.devScanning ? "扫描中…" : "重新扫描"}</button>
            </div>
          </div>
          <div class="subtabs">
            ${DevSubTabs("/dev", r1)}
          </div>
          <div class="roots-bar">
            <span class="muted" style="font-size:12px">开发根目录</span>
            <div class="chips">${rootChips || `<span class="muted">未配置</span>`}<button class="chip chip-add" data-action="dev-add-root">+ 添加目录</button>${exclCount ? `<span class="chip"><span class="mono">已排除 ${exclCount} 项</span></span>` : ""}</div>
            <span class="spacer"></span>
            <span class="muted" style="font-size:12px">最近扫描：${M.esc(ui.devScanning ? "正在扫描…" : scanAt)}</span>
          </div>
          ${ui.devScanning ? `<div class="section" style="padding-bottom:6px"><div class="notice info">${UI.ic("refresh")}<div class="grow">正在扫描 ${roots.length} 个开发目录（示意）… 正在识别项目标记、读取 Cargo metadata 与 Worktree 注册信息。</div><div class="progress indeterminate" style="width:220px"><span></span></div></div></div>` : ""}
          <div class="section" style="padding-top:8px;padding-bottom:8px">
            <div class="metric-cards">
              <div class="metric-card"><div class="n">${allRootProjects.length}</div><div class="l">发现的项目</div><div class="d">${roots.length} 个开发根目录</div></div>
              <div class="metric-card"><div class="n">${M.fmt(totalAll)}</div><div class="l">已识别项目总占用</div><div class="d">含源码、构建产物、依赖与其他文件</div></div>
              <div class="metric-card"><div class="n">${M.fmt(cleanableAll)}</div><div class="l">当前可清理（估算）</div><div class="d">${r1 ? "R1 仅 Rust 增量缓存" : "按当前规则估算，可重建"}</div></div>
              <div class="metric-card"><div class="n">${buildingN} / ${activeN}</div><div class="l">正在构建 / 使用中</div><div class="d">${protectedN} 个受保护 · 正在构建不可清理</div></div>
            </div>
          </div>
          <div class="filter-bar">
            <div class="searchbox">${UI.ic("search")}<input id="dev-q" data-input="dev-q" placeholder="搜索项目名称、路径或仓库…" value="${M.esc(f.q)}" aria-label="搜索项目" /></div>
            ${UI.select("dev-eco", f.eco, [["all", "全部语言"], ["Rust", "Rust"], ["Node", "Node"], ["Go", "Go"], ["Python", "Python"], ["Swift", "Swift"]], 'data-change="dev-eco" aria-label="按语言筛选"')}
            ${UI.select("dev-status", f.status, [["all", "全部状态"], ["active", "使用中"], ["idle", "空闲"], ["building", "正在构建"], ["protected", "受保护"], ["unknown", "状态未知"], ["clean", "无可清理项"]], 'data-change="dev-status" aria-label="按状态筛选"')}
            ${UI.select("dev-sort", f.sort, [["cleanable", "按可清理空间"], ["total", "按总占用"], ["build", "按构建产物"], ["activity", "按最近活动"], ["name", "按名称"]], 'data-change="dev-sort" aria-label="排序方式"')}
            <button class="chip toggle ${f.onlyCleanable ? "on" : ""}" data-action="dev-toggle-cleanable" aria-pressed="${f.onlyCleanable}">仅显示可清理</button>
            <button class="chip toggle ${f.onlyProtected ? "on" : ""}" data-action="dev-toggle-protected" aria-pressed="${f.onlyProtected}">仅显示受保护</button>
            ${anyFilter ? `<button class="link-btn" data-action="dev-clear-filters">清除筛选</button>` : ""}
            <span class="spacer"></span>
            <span class="muted" style="font-size:12px">当前筛选 ${filtered.length} 个 · 可选 ${stats.visibleSelectableCount} 个${r1 ? "（R1 仅 Rust）" : ""}</span>
          </div>
          ${hiddenRootNotice}
          ${roots.length ? `
          ${stats.hiddenCount ? `<div class="section" style="padding-top:0;padding-bottom:8px">${hiddenNotice}</div>` : ""}
          <div class="table-wrap">
            <table class="tbl dev-table">
              <colgroup><col style="width:34px"/><col style="width:${showOpt ? "27%" : "33%"}"/><col style="width:11%"/><col style="width:10%"/>${showOpt ? `<col style="width:10%"/>` : ""}<col style="width:${showOpt ? "15%" : "18%"}"/>${showOpt ? `<col style="width:10%"/>` : ""}<col style="width:14%"/></colgroup>
              <thead><tr>
                <th><input type="checkbox" class="cb" id="dev-select-all-visible" data-change="dev-select-all-visible" ${stats.allVisibleSelected ? "checked" : ""} data-partial="${stats.someVisibleSelected && !stats.allVisibleSelected}" ${stats.visibleSelectableCount === 0 ? "disabled" : ""} aria-label="全选当前筛选结果中可清理的项目" title="全选当前筛选结果中可清理的项目" /></th>
                <th>项目</th><th>类型</th><th class="right">总占用</th>${showOpt ? `<th class="right">构建产物</th>` : ""}<th class="right">可清理</th>${showOpt ? `<th>最近活动</th>` : ""}<th>状态</th>
              </tr></thead>
              <tbody>
                ${rowsHtml || `<tr class="no-hover"><td colspan="${showOpt ? 8 : 6}">${UI.empty("没有匹配的项目", "调整搜索或筛选条件后再试。", `<button class="btn" data-action="dev-clear-filters">清除筛选</button>`)}</td></tr>`}
              </tbody>
            </table>
          </div>
          <div class="section list-footnote"><span class="muted">项目数据为示意。状态含义：使用中 / 空闲 / 正在构建（不可清理）/ 受保护（不可清理）/ 状态未知（保守不清理）/ 无可清理项。批量计划只会包含当前选择的可清理项目。</span></div>` : ""}
        </div>
        ${stats.count > 0 ? `
        <div class="action-bar" id="dev-action-bar">
          <span class="summary">已选 <b>${stats.count}</b> 个项目 · 将清理 <b>${stats.cleanItemCount}</b> 个对象 · 预计释放 <b>${M.fmt(stats.bytes)}</b>${stats.blockedVisible ? ` · 暂不可清理/受保护 <b>${stats.blockedVisible}</b> 个` : ""}</span>
          <span class="spacer"></span>
          <button class="btn" data-action="dev-batch-protect">${UI.ic("shield")}批量保护</button>
          <button class="btn" data-action="dev-clear-sel">取消选择</button>
          <button class="btn-primary" data-action="dev-open-plan">查看清理计划…</button>
        </div>` : ""}
      </div>`;
    const inspector = ui.projectSel ? ProjectInspector() : "";
    return { main, inspector };
  }

  function ProjectInspector() {
    const st = M.state, p = st.data.projects.find((x) => x.id === st.ui.projectSel);
    if (!p) return "";
    const r1 = st.protoMode === "r1";
    const canSel = M.devEligible(p);
    const sel = canSel && !!st.sel.dev[p.id];
    const statusTone = p.status === "building" ? "warn" : p.status === "protected" ? "bad" : p.status === "unknown" ? "warn" : p.status === "active" ? "live" : "neutral";
    const isRust = p.eco === "Rust";
    const scenario = p.rustScenario ? st.data.rustScenarios[p.rustScenario] : null;
    const kindNote = { workspace: "Cargo Workspace", "custom-target": "自定义 target 目录", "custom-builddir": "自定义 build-dir", "shared-target": "共享构建目录（默认保护）", default: "标准 target/" }[p.targetKind] || "标准构建目录";
    const protectNote = p.protected ? `<div class="notice warn" style="margin-top:8px">${UI.ic("shield")}<div class="grow">受保护：${M.esc(p.protectedReason || "用户保护")}。不会进入清理计划。</div></div>` : "";
    const rustImpact = `清理后需要重新编译（增量缓存重建）；不涉及源代码、最终二进制与无法识别的文件。${p.targetKind === "shared-target" ? "共享构建目录默认保护，不清理。" : ""}`;
    const ecoImpact = { Node: "清理 node_modules 后需要重新安装依赖（可能需网络）；lock 文件保留。", Python: "清理 __pycache__ 与测试缓存后自动重建；虚拟环境保留。", Swift: "清理 .build 后需要重新编译；源码与 Package.resolved 保留。", Go: "项目内无构建缓存；Go 全局构建缓存属于用户级缓存（后续阶段）。" }[p.eco] || rustImpact;
    return `
      <aside class="inspector" aria-label="项目详情">
        <div class="inspector-head">
          <div class="grow"><h2>${M.esc(p.name)}</h2><div class="sub mono">${M.esc(p.path)}</div></div>
          <button class="btn-ghost btn btn-sm" data-action="close-inspector" aria-label="关闭项目详情">${UI.ic("x")}</button>
        </div>
        <div class="inspector-body">
          <div class="insp-section">
            <div class="row wrap" style="gap:5px;margin-bottom:8px">
              <span class="tag outline">${M.esc(p.eco)}</span>
              ${p.targetKind === "workspace" ? `<span class="tag neutral">Workspace</span>` : ""}
              <span class="tag ${statusTone}">${M.esc(M.STATUS_LABEL[p.status])}</span>
            </div>
            ${UI.kv([
              ["完整路径", `<span class="mono" style="font-size:11px;overflow-wrap:anywhere">${M.esc(p.path)}</span>`],
              ["所属仓库", `${M.esc(p.repo)} · 分支 <span class="mono">${M.esc(p.branch)}</span> · 非 Worktree 路径`],
              ["项目类型", `${M.esc(p.eco)} · ${M.esc(kindNote)}`],
              ["总占用", `<b>${M.fmt(p.total)}</b>`],
            ])}
          </div>
          <div class="insp-section">
            <h3>占用构成</h3>
            <div class="assoc-row"><div class="grow"><div class="a-name">构建产物</div><div class="a-path">其中当前可清理：${M.fmt(p.cleanable)}（${M.esc(p.cleanLabel)}）</div></div><div class="a-side"><b>${M.fmt(p.components.build)}</b></div></div>
            <div class="assoc-row"><div class="a-name grow">依赖</div><div class="a-side">${M.fmt(p.components.deps)}</div></div>
            <div class="assoc-row"><div class="grow"><div class="a-name">源代码（永不清理）</div><div class="a-path">仅统计，不进入任何清理规则</div></div><div class="a-side">${M.fmt(p.components.source)}</div></div>
            <div class="assoc-row"><div class="a-name grow">其他文件</div><div class="a-side">${M.fmt(p.components.other)}</div></div>
          </div>
          <div class="insp-section">
            <h3>保护与清理影响</h3>
            ${UI.kv([
              ["可清理内容", canSel ? `<b>${M.fmt(p.cleanable)}</b>（${M.esc(p.cleanLabel)}）` : (p.cleanable > 0 ? `<span class="tag outline">当前不可清理</span> ${M.fmt(p.cleanable)}` : "—")],
              ["保护内容", "源代码、lock 文件、最终二进制、未知文件；共享构建目录默认保护"],
              ["清理影响", M.esc(ecoImpact)],
              ["活动证据", `最近活动：${M.esc(p.activity)}（来源：项目内文件修改时间；仅展示，不作为自动清理依据）`],
            ])}
            ${protectNote}
            ${p.cleanedAt ? `<div class="sub muted" style="margin-top:6px">最近清理：${M.esc(p.cleanedAt)}（已从可清理估算中扣除）</div>` : ""}
          </div>
          <div class="insp-section">
            ${UI.tech("技术详情", `
              <p>Cargo：<code>cargo metadata --no-deps</code> 解析 workspace/target_directory/build_directory；增量缓存按 7 天保留期与构建锁（<code>.cargo-lock</code>）判定。</p>
              <p>共享目录：<code>${p.targetKind === "shared-target" ? "多个 Cargo 项目引用同一 target 路径 → 默认保护" : "未发现其他项目引用此构建目录"}</code></p>
              <p>项目识别依据：${M.esc({ Rust: "Cargo.toml / Cargo workspace", Node: "package.json", Go: "go.mod", Python: "pyproject.toml", Swift: "Package.swift" }[p.eco] || "项目标记文件")}；不读取/不执行项目脚本。</p>
              ${scenario ? `<p>关联 Rust 场景：<code>${M.esc(scenario.id)}</code>（${M.esc(scenario.buildDirNote)}）</p>` : ""}
            `)}
          </div>
        </div>
        <div class="insp-foot">
          ${isRust ? `<button class="btn-primary btn-sm" data-action="dev-open-rust" data-id="${p.id}">${UI.ic("pkg")}查看 Rust 产物</button>` : `<span class="muted" style="font-size:11px">${p.eco} 清理能力在后续阶段提供</span>`}
          ${canSel ? `<button class="btn btn-sm" data-action="dev-toggle-select" data-id="${p.id}">${sel ? "从批量选择中移除" : "加入批量选择"}</button>` : ""}
          ${!p.protected ? `<button class="btn btn-sm" data-action="dev-protect" data-id="${p.id}">${UI.ic("shield")}永久保护</button>` : ""}
          <button class="btn btn-sm" data-action="open-in-finder">${UI.ic("folder")}Finder</button>
        </div>
      </aside>`;
  }

  // ═══════════════════════ Rust 构建产物 ═══════════════════════
  function RustView() {
    const st = M.state, ui = st.ui, r1 = st.protoMode === "r1";
    const sc = M.rustScenario(), mode = M.rustMode();
    const selStats = M.rustSelStats();
    const rows = sc.rows || [];
    const modeLabel = { light: "轻量清理", standard: "标准清理", full: "完整构建清理", custom: "自定义清理" }[mode];
    const stateTone = sc.buildState === "building" ? "warn" : sc.buildState === "unknown" ? "warn" : "live";
    const infoOf = (r) => M.rustRowInfo(r, mode, sc);
    const groups = [
      { key: "selectable", title: "本次可清理", hint: `模式：${modeLabel} · 勾选要清理的对象`, rows: rows.filter((r) => infoOf(r).selectable) },
      { key: "stat", title: "仅统计（当前模式不清理）", hint: "可以查看占用，但不会进入本次计划", rows: rows.filter((r) => { const inf = infoOf(r); return inf.key === "stat" || inf.key === "cleaned"; }) },
      { key: "blocked", title: "受保护 / 暂时无法清理", hint: "始终保护或当前无法确认，不会进入清理计划", rows: rows.filter((r) => { const k = infoOf(r).key; return k === "protected" || k === "blocked" || k === "unknown"; }) },
    ];
    const expected = (m) => M.sum(M.rustSelectableRows(m, sc), (r) => r.size);
    const modeCards = r1 ? `
      <div class="section" style="padding-top:0;padding-bottom:10px">
        <div class="notice info">${UI.ic("info")}<div class="grow"><b>R1 实施范围</b>：只支持清理已确认安全的 <b>增量构建缓存</b>（直接删除，可重建，不可恢复）；其余构建产物仅统计，不会提供清理入口。移除 Worktree、依赖/完整构建产物清理将在后续阶段提供。</div></div>
      </div>` : `
      <div class="mode-cards">
        ${[["light", "轻量清理", "只清理增量缓存（incremental）；不需要完整重新编译", "推荐 · R1 支持"], ["standard", "标准清理", "增量缓存 + 旧指纹/构建脚本输出/旧依赖产物；需要重新编译依赖", "无需重新下载"], ["full", "完整构建清理", "该 profile 全部已识别构建产物；需要完整重新编译", "保留最终二进制"], ["custom", "自定义清理", "逐项目标目录/构建产物勾选；默认不选择任何项", "精确控制"]].map(([m, title, desc, impact]) => `
          <button type="button" class="mode-card ${mode === m ? "on" : ""}" data-action="rust-mode" data-id="${m}" aria-pressed="${mode === m}">
            <div class="t">${M.esc(title)}${m === "light" ? ` <span class="tag live">推荐</span>` : ""}</div>
            <div class="d">${M.esc(desc)}</div>
            <div class="s">${M.esc(impact)} · 预计 ${M.fmt(expected(m))}</div>
            <div class="s muted">直接删除 · 不可恢复（可重新构建）</div>
          </button>`).join("")}
      </div>`;
    const state_checked = (id) => !!st.sel.rust[id];
    const rowHtml = (r) => {
      const inf = infoOf(r);
      const isSel = state_checked(r.id);
      const tone = inf.key === "cleanable" ? "live" : inf.key === "protected" ? "neutral" : inf.key === "blocked" ? "warn" : inf.key === "cleaned" ? "live" : "";
      const icon = inf.key === "protected" ? "lock" : inf.key === "blocked" ? "alert" : inf.key === "cleanable" ? null : null;
      return `<tr class="${inf.selectable ? "" : "no-hover"} ${inf.key === "cleaned" ? "row-cleaned" : ""}" data-row-id="${M.esc(r.id)}">
        <td class="checkcell">${inf.selectable ? `<input type="checkbox" class="cb" data-check="rust-item" data-id="${M.esc(r.id)}" ${isSel ? "checked" : ""} aria-label="选择 ${M.esc(r.dir)}" />` : `<span class="row-inline" style="color:var(--text-muted)">${UI.ic(inf.key === "protected" ? "lock" : inf.key === "blocked" ? "alert" : "info")}</span>`}</td>
        <td><div class="fw5 mono" style="font-size:12px;overflow-wrap:anywhere">${M.esc(r.dir)}</div><div class="sub">${M.esc(r.note || "")}</div>${r.tech ? UI.tech("技术详情", `<p>${M.esc(r.tech)}</p><p>类别：${M.esc(r.category)} · Profile：${M.esc(r.profile)}${r.flags && r.flags.light ? " · 可纳入 R1 轻量清理" : ""}</p>`) : ""}</td>
        <td><span class="tag outline">${M.esc(r.profile)}</span></td>
        <td><span class="tag ${tone}">${icon ? UI.ic(icon) : ""}${M.esc(inf.label)}</span>${inf.key === "cleanable" && mode === "custom" && !isSel ? ` <span class="sub muted">未选择</span>` : ""}</td>
        <td class="right fw5">${M.fmt(r.size)}</td>
      </tr>`;
    };
    const sectionsHtml = groups.filter((g) => g.rows.length).map((g) => `
      <div class="rust-group">
        <div class="group-head static"><span class="fw6">${M.esc(g.title)}</span><span class="tag ${g.key === "selectable" ? "live" : g.key === "stat" ? "neutral" : "warn"}">${g.rows.length}</span><span class="hint muted">${M.esc(g.hint)}</span><span class="grow"></span><span class="secondary" style="font-size:12px">${M.fmt(M.sum(g.rows, (r) => r.size))}</span></div>
        <table class="tbl rust-table"><colgroup><col style="width:34px"/><col/><col style="width:130px"/><col style="width:170px"/><col style="width:90px"/></colgroup>
        <thead><tr><th></th><th>对象</th><th>Profile</th><th>状态</th><th class="right">大小</th></tr></thead>
        <tbody>${g.rows.map(rowHtml).join("")}</tbody></table>
      </div>`).join("");
    const pathLine = `<div class="panel"><div class="panel-row"><span class="tag outline mono">target/</span><div class="grow mono secondary" style="font-size:12px">${M.esc(sc.targetDir)}</div><span class="secondary" style="font-size:12px">${M.esc(sc.buildDirNote)}</span></div></div>`;
    const scenarioOptions = st.data.rustScenarioOrder.map((k) => [k, st.data.rustScenarios[k].label]);
    return `
      <div class="view-main">
        <div class="view-scroll" data-scroll="rust">
          <div class="page-head">
            <div>
              <div class="crumbs" style="margin-bottom:4px"><button data-go="/dev">开发清理</button>${UI.ic("chev-r")}<span class="muted">${M.esc(sc.projectName)}</span>${UI.ic("chev-r")}<span>Rust 构建产物</span></div>
              <h1>Rust 构建产物</h1>
              <p>${sc.projectPath} · 基于 <span class="mono">cargo metadata</span> 识别 target / build 目录；清理前验证构建状态与目录未变化。</p>
            </div>
            <div class="actions">
              <label class="proto-inline">${UI.tag("原型场景", "outline")}
                ${UI.select("rust-scenario", st.ui.rustScenario, scenarioOptions, 'data-change="rust-scenario" aria-label="原型场景选择"')}
              </label>
              <span class="tag ${stateTone}">${UI.ic(sc.buildState === "idle" ? "check" : "alert")}${M.esc(sc.buildStateText)}</span>
            </div>
          </div>
          <div class="section" style="padding-top:0;padding-bottom:10px">${pathLine}</div>
          ${sc.banner ? `<div class="section" style="padding-top:0;padding-bottom:10px">${UI.notice(sc.shared || sc.buildState !== "idle" ? "warn" : "info", sc.shared || sc.buildState !== "idle" ? "alert" : "info", M.esc(sc.banner))}</div>` : ""}
          ${modeCards}
          ${!r1 && mode === "custom" ? `<div class="section" style="padding-top:0;padding-bottom:10px">${UI.notice("info", "info", "自定义模式默认不选择任何对象；只有勾选的可清理对象会进入计划的快照。")}</div>` : ""}
          ${r1 && sc.buildState !== "idle" ? "" : ""}
          <div class="section" style="padding-top:0">
            <div class="panel rust-panel">
              ${sectionsHtml || UI.empty("没有可清理或可统计的构建产物", r1 ? "该项目没有可清理的增量缓存。" : "调整原型场景查看其他状态。")}
            </div>
            <div class="section" style="padding:10px 0 0">
              ${UI.tech("始终保护的内容与判定说明", `
                <p>始终保护：最终二进制（target/debug|release 下可执行文件）、无法识别的文件/目录（不在 Cargo 生成物白名单内）、<code>.cargo-lock</code>、源代码与 lock 文件。</p>
                <p>共享构建目录（多个项目引用同一 target 路径）：默认保护，不自动清理。</p>
                <p>构建状态：当构建锁（<code>.cargo-lock</code>）被持有 → 正在编译，不可清理；无法确认构建状态 → 保守处理，不可清理。原型中的“构建中 / 未知”为示意状态。</p>
                <p>执行前复核：重新检查构建状态、目标目录未变化；复核只会跳过或缩小计划，不会加入计划外对象。</p>
                <p>R1 不清理 registry 缓存、不调用 <code>cargo clean</code>、不删除未知文件。</p>
              `)}
            </div>
          </div>
        </div>
        <div class="action-bar" id="rust-action-bar">
          <span class="summary">已选 <b>${selStats.count}</b> 项 · 预计释放 <b>${M.fmt(selStats.bytes)}</b> <span class="muted">（直接删除；可重新构建，不可恢复）</span></span>
          <span class="spacer"></span>
          ${selStats.selectableCount > 0 ? `<button class="btn btn-sm" data-action="rust-select-all">全选可清理</button><button class="btn btn-sm" data-action="rust-clear">取消全选</button>` : ""}
          <button class="btn" data-go="/dev">返回项目</button>
          <button class="btn-primary" data-action="rust-open-plan" ${selStats.count === 0 ? "disabled" : ""}>生成清理计划…</button>
        </div>
      </div>`;
  }

  // ═══════════════════════ Git Worktree ═══════════════════════
  function WorktreesView() {
    const st = M.state, ui = st.ui, r1 = st.protoMode === "r1";
    const f = st.filters.wt;
    const visible = M.wtVisible();
    const stats = M.wtSelStats();
    const repos = M.wtRepos();
    const all = M.wtActive();
    const totalBytes = M.sum(all, (w) => w.total);
    const buildBytes = M.sum(all, (w) => w.buildCleanable);
    const showOpt = !ui.wtSel || window.innerWidth <= 1120;
    const hiddenNotice = stats.hiddenCount ? `<div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("info", "info", `另有 <b>${stats.hiddenCount}</b> 个已选 Worktree 被当前筛选隐藏（构建产物 <b>${M.fmt(stats.hiddenBytes)}</b>），仍会进入本次构建产物清理计划。`, `<button class="btn btn-sm" data-action="wt-show-hidden">查看隐藏选择</button><button class="btn btn-sm" data-action="wt-deselect-hidden">取消隐藏选择</button>`)}</div>` : "";
    const groups = repos.map((repo) => {
      const sum = M.wtRepoSummary(repo);
      const list = visible[repo] || [];
      const collapsed = !!ui.wtCollapsed[repo];
      const visEligible = list.filter((w) => w.buildEligible);
      const allSel = visEligible.length > 0 && visEligible.every((w) => st.sel.wt[w.id]);
      const someSel = visEligible.some((w) => st.sel.wt[w.id]);
      const rows = list.map((w) => {
        const tags = [];
        if (w.main) tags.push(`<span class="tag neutral">主工作树</span>`);
        if (w.dirty) tags.push(`<span class="tag warn">已修改 ${w.dirty}</span>`);
        if (w.staged) tags.push(`<span class="tag warn">暂存 ${w.staged}</span>`);
        if (w.untracked) tags.push(`<span class="tag warn">未跟踪 ${w.untracked}</span>`);
        if (w.ignoredProtected) tags.push(`<span class="tag warn">受保护文件 ${w.ignoredProtected}</span>`);
        if (w.ignoredRegen && !w.ignoredProtected) tags.push(`<span class="tag neutral">可再生 ignored</span>`);
        if (w.locked) tags.push(`<span class="tag bad">已锁定</span>`);
        if (w.detached) tags.push(`<span class="tag bad">Detached</span>`);
        if (w.dirChanged) tags.push(`<span class="tag warn">目录已变化</span>`);
        if (w.registrationIssue) tags.push(`<span class="tag bad">注册异常</span>`);
        if (w.externalUnavailable) tags.push(`<span class="tag bad">外置盘不可用</span>`);
        if (w.submoduleIssue) tags.push(`<span class="tag warn">子模块异常</span>`);
        if (w.building) tags.push(`<span class="tag warn">正在编译</span>`);
        if (w.userProtected) tags.push(`<span class="tag bad">用户保护</span>`);
        if (w.prunable) tags.push(`<span class="tag wait">目录缺失</span>`);
        if (!tags.length) tags.push(`<span class="tag live">干净</span>`);
        const mergeTag = w.integration === "main" ? `<span class="tag neutral">主工作树</span>` : w.integration === "integrated" ? `<span class="tag live">${UI.ic("check")}明确已集成</span>` : w.integration === "suspect" ? `<span class="tag warn">疑似已集成 · 人工审查</span>` : w.integration === "unmerged" ? `<span class="tag bad">未合并</span>` : `<span class="tag warn">无法确认</span>`;
        const agentTag = w.activeAgent === "active" ? `<span class="tag bad">已确认活跃</span>` : w.activeAgent === "unknown" ? `<span class="tag outline">无法确认</span>` : `<span class="tag neutral">已确认空闲</span>`;
        return `<tr tabindex="0" role="button" data-action="wt-open" data-id="${w.id}" class="${ui.wtSel === w.id ? "selected" : ""}" aria-label="查看 Worktree ${M.esc(w.name)}">
          <td class="checkcell"><input type="checkbox" class="cb" data-check="wt-item" data-id="${w.id}" ${st.sel.wt[w.id] && w.buildEligible ? "checked" : ""} ${w.buildEligible ? "" : "disabled"} title="${M.esc(w.buildEligible ? "选择清理该 Worktree 的构建产物" : (w.buildBlockReason || "无构建产物"))}" aria-label="选择 ${M.esc(w.name)} 清理构建产物" /></td>
          <td><div class="fw5 ellipsis" title="${M.esc(w.name)}">${M.esc(w.name)}</div><div class="sub mono ellipsis" title="${M.esc(w.branch + " · " + w.head)}">${M.esc(w.branch)} · ${M.esc(w.head)}</div></td>
          <td class="right fw5">${M.fmt(w.total)}</td>
          <td class="right secondary">${w.build ? M.fmt(w.build) : "—"}</td>
          ${showOpt ? `<td class="secondary">${M.esc(w.activity)}</td>` : ""}
          <td><div class="wt-status">${tags.join("")}</div></td>
          <td>${mergeTag}</td>
          ${showOpt ? `<td>${agentTag}</td>` : ""}
          <td><span class="tag ${w.recommend.tone}">${M.esc(w.recommend.text)}</span></td>
        </tr>`;
      }).join("");
      return `<div class="wt-group" data-repo="${M.esc(repo)}">
        <div class="group-head wt-group-head ${collapsed ? "collapsed" : ""}">
          <button class="fold-btn" type="button" data-action="wt-toggle-repo" data-id="${M.esc(repo)}" aria-expanded="${!collapsed}" aria-label="展开或收起 ${M.esc(repo)}">${UI.ic("chev-d")}</button>
          <input type="checkbox" class="cb" data-check="wt-repo" data-id="${M.esc(repo)}" ${allSel ? "checked" : ""} data-partial="${someSel && !allSel}" ${visEligible.length === 0 ? "disabled" : ""} aria-label="选择 ${M.esc(repo)} 中可清理构建产物的 Worktree" />
          <span class="fw6">${M.esc(repo)}</span>
          <span class="muted" style="font-size:12px">${sum.count} 个 Worktree</span>
          <span class="wt-sum-chips">
            <span class="tag outline">总占用 ${M.fmt(sum.total)}</span>
            <span class="tag outline">可清理构建产物 ${M.fmt(sum.buildCleanable)}</span>
            <span class="tag live">可移除 ${sum.removable}</span>
            <span class="tag warn">需人工确认 ${sum.review}</span>
            <span class="tag neutral">受保护/阻止 ${sum.protectedCount}</span>
          </span>
        </div>
        ${collapsed ? "" : `<div class="table-wrap"><table class="tbl wt-table">
          <colgroup><col style="width:34px"/><col style="width:${showOpt ? "21%" : "26%"}"/><col style="width:9%"/><col style="width:9%"/>${showOpt ? `<col style="width:9%"/>` : ""}<col style="width:${showOpt ? "18%" : "22%"}"/><col style="width:13%"/>${showOpt ? `<col style="width:10%"/>` : ""}<col style="width:${showOpt ? "13%" : "17%"}"/></colgroup>
          <thead><tr><th></th><th>Worktree / 分支</th><th class="right">总占用</th><th class="right">构建产物</th>${showOpt ? `<th>最近活动</th>` : ""}<th>Git 状态</th><th>合并状态</th>${showOpt ? `<th>活跃任务</th>` : ""}<th>推荐操作</th></tr></thead>
          <tbody>${rows || `<tr class="no-hover"><td colspan="${showOpt ? 9 : 7}">${UI.empty("该仓库没有符合条件的 Worktree", "调整搜索或筛选条件后再试。")}</td></tr>`}</tbody>
        </table></div>`}
      </div>`;
    }).join("");
    const main = `
      <div class="view-main">
        <div class="view-scroll" data-scroll="wt">
          <div class="page-head">
            <div>
              <h1>Git Worktree</h1>
              <p>${r1 ? "R1 只读分析：按仓库查看 Worktree 状态与占用，并支持清理符合安全条件的构建产物。移除 Worktree 将在后续阶段提供。" : "按仓库分组管理 Worktree：清理构建产物、移除 Worktree（保留分支）严格分离；仅提交祖先关系被确认已集成的干净 Worktree 才可移除。"}</p>
            </div>
            <div class="actions">
              <button class="btn btn-sm" data-action="wt-expand-all">全部展开</button>
              <button class="btn btn-sm" data-action="wt-collapse-all">全部折叠</button>
            </div>
          </div>
          <div class="subtabs">
            ${DevSubTabs("/dev/worktrees", r1)}
            <span class="spacer" style="flex:1"></span>
            <div class="searchbox">${UI.ic("search")}<input id="wt-q" data-input="wt-q" placeholder="搜索 Worktree、分支或仓库…" value="${M.esc(f.q)}" aria-label="搜索 Worktree" /></div>
            ${UI.select("wt-status", f.status, [["all", "全部状态"], ["removable", "可移除"], ["review", "需人工确认 / 未合并"], ["protected", "受保护或阻止"], ["buildable", "可清理构建产物"], ["prunable", "失效注册记录"]], 'data-change="wt-status" aria-label="按状态筛选 Worktree"')}
            ${UI.select("wt-sort", f.sort, [["size", "按占用排序"], ["build", "按构建产物排序"], ["activity", "按最近活动排序"], ["name", "按名称排序"]], 'data-change="wt-sort" aria-label="Worktree 排序方式"')}
          </div>
          <div class="section" style="padding-top:0;padding-bottom:8px">
            ${UI.notice(r1 ? "info" : "info", "shield", r1 ? `R1 仅支持查看 Worktree 与清理构建产物（直接删除、可重建）；<b>不会移除 Worktree、不会删除分支</b>。` : `安全规则：仅「明确已集成（提交祖先关系）」且无未提交修改、无受保护本地文件（.env/密钥等）、未锁定、无活跃任务的干净 Worktree 可移除；疑似已集成（补丁/内容等价证据）仅作人工审查线索，默认不移除。`)}
          </div>
          ${stats.hiddenCount ? hiddenNotice : ""}
          <div class="section" style="padding-top:0;padding-bottom:8px">
            <span class="muted" style="font-size:12px">共 ${all.length} 个 Worktree · 总占用 ${M.fmt(totalBytes)} · 可清理构建产物 ${M.fmt(buildBytes)} · 分布在 ${repos.length} 个仓库</span>
          </div>
          <div class="wt-groups">${groups || UI.empty("没有发现 Worktree", "在开发根目录中添加包含 Git 仓库的项目后重新扫描。")}</div>
          <div class="section list-footnote"><span class="muted">数据为示意。合并状态等级：明确已集成（提交历史 ancestry 证据）＞ 疑似已集成（patch-id / squash / tree 等价等仅内容证据，需人工审查）＞ 未合并 / 无法确认（阻止移除）。</span></div>
        </div>
        ${stats.count > 0 ? `
        <div class="action-bar" id="wt-action-bar">
          <span class="summary">已选 <b>${stats.count}</b> 个 Worktree · 预计清理构建产物 <b>${M.fmt(stats.bytes)}</b> <span class="muted">（仅清理构建产物；直接删除、可重建；Worktree 本体与分支不变）</span></span>
          <span class="spacer"></span>
          <button class="btn" data-action="wt-clear-sel">取消选择</button>
          <button class="btn-primary" data-action="wt-open-plan">查看清理计划…</button>
        </div>` : ""}
      </div>`;
    const inspector = ui.wtSel ? WorktreeInspector() : "";
    return { main, inspector };
  }

  function DevSubTabs(active, r1) {
    const tabs = r1 ? [[ "/dev", "项目"], ["/dev/worktrees", "Worktree"]] : [["/dev", "项目"], ["/dev/worktrees", "Worktree"], ["/dev/caches", "全局缓存"], ["/dev/agents", "Agent 遗留"]];
    return `<div class="segmented">${tabs.map(([to, label]) => `<button type="button" class="${active === to ? "on" : ""}" data-go="${to}" aria-pressed="${active === to}">${M.esc(label)}</button>`).join("")}</div>`;
  }

  function WorktreeInspector() {
    const st = M.state, w = st.data.worktrees.find((x) => x.id === st.ui.wtSel);
    if (!w) return "";
    const r1 = st.protoMode === "r1";
    const mergeText = w.integration === "main" ? "主工作树" : w.integration === "integrated" ? "明确已集成" : w.integration === "suspect" ? "疑似已集成（仅内容证据 · 需人工审查）" : w.integration === "unmerged" ? "未合并" : "无法确认";
    const mergeTone = w.integration === "integrated" || w.integration === "main" ? "live" : w.integration === "suspect" ? "warn" : w.integration === "unmerged" ? "bad" : "warn";
    const agentText = w.activeAgent === "active" ? "已确认活跃（MuxLayer 管理的会话正在此目录工作）" : w.activeAgent === "unknown" ? "无法确认（外部 Agent 的活动状态不可知）" : "已确认空闲（没有已知任务）";
    const ignoredProt = w.ignored.filter((i) => i.kind === "protected");
    const blockedList = w.reasons.filter(([label]) => !["主工作树"].includes(label) || !w.removable);
    const anyLockBlocks = w.locked || w.detached || w.dirty || w.staged || w.untracked || w.ignoredProtected || w.submoduleIssue || w.registrationIssue || w.externalUnavailable || w.dirChanged || w.prunable || w.userProtected || w.building || w.activeAgent === "active";
    return `
      <aside class="inspector" aria-label="Worktree 详情">
        <div class="inspector-head">
          <div class="grow"><h2>${M.esc(w.name)}</h2><div class="sub mono">${M.esc(w.path)}</div></div>
          <button class="btn-ghost btn btn-sm" data-action="close-inspector" aria-label="关闭 Worktree 详情">${UI.ic("x")}</button>
        </div>
        <div class="inspector-body">
          <div class="insp-section">
            <div class="row wrap" style="gap:5px;margin-bottom:8px">
              <span class="tag outline">${M.esc(w.repo)}</span>
              <span class="tag ${w.recommend.tone}">${M.esc(w.recommend.text)}</span>
              ${w.needsExternalWarning ? `<span class="tag outline">外部任务：无法确认</span>` : ""}
            </div>
            ${UI.kv([
              ["所属仓库", M.esc(w.repo)],
              ["分支", `<span class="mono">${M.esc(w.branch)}</span>`],
              ["HEAD", `<span class="mono">${M.esc(w.head)}</span>`],
              ["主工作树", w.main ? "是（不可移除）" : "否（linkage worktree）"],
              ["合并状态", `<span class="tag ${mergeTone}">${M.esc(mergeText)}</span>`],
              ["合并证据", w.evidence ? `${M.esc(w.evidence.text)}${w.evidence.type === "ancestry" || w.evidence.type === "main" ? "" : `<div class="sub muted">仅内容等价证据，不是提交祖先关系 → 仅供人工审查，不自动移除</div>`}` : "无"],
              ["未提交修改", `${w.dirty} 处修改 · ${w.staged} 处暂存 · ${w.untracked} 个未跟踪`],
              ["活跃任务", `<span class="tag ${w.activeAgent === "active" ? "bad" : w.activeAgent === "unknown" ? "outline" : "neutral"}">${M.esc(agentText)}</span>`],
              ["构建状态", w.building ? "正在编译" : w.buildEligible || w.build > 0 ? "未在编译" : "无构建产物"],
              ["总占用", `<b>${M.fmt(w.total)}</b>（构建产物 ${M.fmt(w.build)} · 源代码 ${M.fmt(w.source)} · 其他 ${M.fmt(w.other)}）`],
              ["最近活动", `${M.esc(w.activity)}（<span class="muted">文件修改时间，仅展示，不作为安全依据</span>）`],
            ])}
          </div>
          ${ignoredProt.length ? `
          <div class="insp-section">
            ${UI.notice("warn", "shield", `<b>发现需要保留的本地文件</b>：${ignoredProt.map((i) => `<span class="mono">${M.esc(i.name)}</span>`).join("、")}。已阻止移除 Worktree；<b>不会移动、复制或删除</b>这些受保护文件。请自行处理需要保留的文件后重新检查。`)}
            <div style="margin-top:8px"><button class="btn btn-sm" data-action="wt-locate-protected" data-id="${w.id}">${UI.ic("folder")}查看文件所在位置</button></div>
          </div>` : ""}
          ${w.dirChanged || w.building || w.registrationIssue ? `<div class="insp-section"><div class="row"><button class="btn btn-sm" data-action="wt-recheck" data-id="${w.id}">${UI.ic("refresh")}重新检查</button><span class="muted" style="font-size:11px">执行前总是会再次检查状态</span></div></div>` : ""}
          ${w.integration === "suspect" ? `<div class="insp-section">${UI.notice("warn", "alert", `<b>疑似已集成，仅供人工审查</b>：${M.esc(w.evidence ? w.evidence.text : "")}。该证据是内容等价而不是提交历史，<b>默认不会移除</b>。请人工确认后再决定是否保留或手动处理。`)}</div>` : ""}
          ${(!w.removable && !w.main && w.integration === "integrated") ? `<div class="insp-section"><h3>移除前的阻止项</h3>${w.reasons.map(([label, text]) => `<div class="row" style="align-items:flex-start;gap:7px;margin-bottom:5px"><span style="color:var(--warning);display:inline-flex;margin-top:1px">${UI.ic("alert")}</span><div><b style="font-size:12px">${M.esc(label)}</b><div class="secondary" style="font-size:12px">${M.esc(text)}</div></div></div>`).join("")}</div>` : ""}
          ${w.integration === "unmerged" ? `<div class="insp-section"><h3>未合并提交</h3><div class="secondary" style="font-size:12px">该分支还有提交未进入基准分支。移除 Worktree 不会删除分支或提交；但仍建议先合并或推送。</div></div>` : ""}
          <div class="insp-section">
            ${UI.tech("技术详情", `
              <p>发现方式：<code>git worktree list --porcelain -z</code>（只读）。合并判定：明确已集成 = <code>merge-base --is-ancestor</code> 等提交祖先关系证据；疑似 = patch-id / squash 内容等价 / tree 等价 / merge-tree 未新增等（仅内容证据）；未合并 = 无集成证据；无法确认 = git 命令失败或注册异常。</p>
              <p>移除方式（后续阶段）：<code>git worktree remove &lt;path&gt;</code>，不使用 <code>--force</code>；分支保留；不执行项目 hooks。受保护本地文件（.env、*.pem、密钥、用户保护路径）永不自动移动或删除。</p>
              ${w.ignored.length ? `<p>ignored 文件（Git 不会保护）：${w.ignored.map((i) => `${M.esc(i.name)}（${i.kind === "protected" ? "受保护" : "可再生"}）`).join("、")}</p>` : ""}
              ${w.activeAgent === "unknown" ? `<p>外部 Agent 活跃状态未接入 → 标记为无法确认；确认移除时会额外提示。</p>` : ""}
            `)}
          </div>
        </div>
        <div class="insp-foot">
          ${w.buildEligible ? `<button class="btn-sm btn" data-action="wt-open-build-plan" data-id="${w.id}">${UI.ic("pkg")}仅清理构建产物（${M.fmt(w.buildCleanable)}）</button>` : (w.build > 0 && w.buildBlockReason ? `<span class="muted" style="font-size:11px">构建产物：${M.esc(w.buildBlockReason)}</span>` : "")}
          ${!r1 && w.removable ? `<button class="btn btn-sm" data-action="wt-open-remove" data-id="${w.id}">${UI.ic("git")}移除 Worktree（保留分支）</button>` : ""}
          ${!r1 && w.prunable ? `<button class="btn btn-sm" data-action="wt-open-prune" data-id="${w.id}">${UI.ic("broom")}清理失效注册记录</button>` : ""}
          ${r1 ? `<span class="muted" style="font-size:11px">R1 仅支持查看与清理构建产物</span>` : ""}
          <button class="btn btn-sm" data-action="open-in-finder">${UI.ic("folder")}Finder</button>
        </div>
      </aside>`;
  }

  // ═══════════════════════ 全局缓存 / Agent 遗留（完整产品模式） ═══════════════════════
  const GLOBAL_CACHES = [
    { id: "gc-cargo", name: "Cargo 下载缓存（registry cache）", path: "~/.cargo/registry/cache", size: 1280 * 1024 * 1024, tier: "可重新下载", note: "删除后需要重新下载依赖（需网络）；~/.cargo/bin 与凭据永不清理" },
    { id: "gc-go", name: "Go 构建缓存", path: "~/Library/Caches/go-build", size: 2150 * 1024 * 1024, tier: "可再生", note: "重新编译时自动生成；离线可用" },
    { id: "gc-pip", name: "pip / uv 下载缓存", path: "~/Library/Caches/pip, uv", size: 840 * 1024 * 1024, tier: "可重新下载", note: "删除后需重新下载包" },
    { id: "gc-xcode", name: "Xcode DerivedData", path: "~/Library/Developer/Xcode/DerivedData", size: 4200 * 1024 * 1024, tier: "可再生", note: "可重新编译生成；Archives 与模拟器数据永不默认清理" },
    { id: "gc-npm", name: "npm / pnpm 存储", path: "~/.npm/_cacache, pnpm store", size: 1960 * 1024 * 1024, tier: "可重新下载", note: "可能被多个项目的硬链接引用；实际释放以 store 引用为准" },
    { id: "gc-brew", name: "Homebrew 下载缓存", path: "~/Library/Caches/Homebrew", size: 720 * 1024 * 1024, tier: "可重新下载", note: "删除后需重新下载；不执行 brew 命令" },
  ];
  function CachesView() {
    return `
      <div class="view-main"><div class="view-scroll" data-scroll="caches">
        <div class="page-head"><div><h1>全局开发缓存</h1><p>不属于任何项目的用户级开发缓存。当前阶段仅展示占用与说明（清理能力在后续阶段评估）。</p></div></div>
        <div class="subtabs">${DevSubTabs("/dev/caches", false)}</div>
        <div class="section" style="padding-top:0">${UI.notice("info", "info", "全局缓存可能被多个项目共享（例如硬链接 / 共享构建目录），清理后的实际释放量可能小于估算；当前仅统计展示。")}</div>
        <div class="table-wrap"><table class="tbl">
          <colgroup><col style="width:28%"/><col style="width:26%"/><col style="width:14%"/><col style="width:32%"/></colgroup>
          <thead><tr><th>缓存</th><th>路径</th><th class="right">占用</th><th>说明</th></tr></thead>
          <tbody>${GLOBAL_CACHES.map((c) => `<tr class="no-hover"><td><div class="fw5">${M.esc(c.name)}</div><span class="tag outline">${M.esc(c.tier)}</span></td><td class="mono secondary" style="font-size:11px;overflow-wrap:anywhere">${M.esc(c.path)}</td><td class="right fw5">${M.fmt(c.size)}</td><td class="secondary"><div>${M.esc(c.note)}</div><span class="tag outline">后续阶段支持清理</span></td></tr>`).join("")}</tbody>
        </table></div>
        <div class="section list-footnote"><span class="muted">数据为示意。全局缓存清理需单独的安全评估（工具链引用 / 多项目共享 / 实际释放量），不会在 R1 提供。</span></div>
      </div></div>`;
  }
  function AgentsView() {
    return `
      <div class="view-main"><div class="view-scroll" data-scroll="agents">
        <div class="page-head"><div><h1>Agent 遗留</h1><p>第一版永不清理 AI Coding Agent 的会话、记忆、配置、凭据与任务数据；仅说明可以按证据处理的开发遗留入口。</p></div>
          <div class="actions"><button class="btn" data-go="/dev/worktrees">${UI.ic("git")}查看 Worktree</button></div>
        </div>
        <div class="subtabs">${DevSubTabs("/dev/agents", false)}</div>
        <div class="section" style="padding-top:0"><div class="panel">
          <div class="panel-head">Agent 数据（只读 · 永久保护）</div>
          <div class="finding"><div class="f-icon">${UI.ic("bot")}</div><div class="grow"><div class="fw5">Claude Code 会话、项目记忆与配置</div><div class="secondary" style="font-size:12px">~/.claude/projects · 约 2.31 GB · 含聊天历史、记忆、MCP 配置与凭据引用</div></div><div class="f-actions">${UI.tag("受保护 · 不参与清理", "live", "shield")}</div></div>
          <div class="finding"><div class="f-icon">${UI.ic("bot")}</div><div class="grow"><div class="fw5">Codex 会话与配置</div><div class="secondary" style="font-size:12px">~/.codex/sessions · 约 641 MB · 会话历史、登录凭据、配置</div></div><div class="f-actions">${UI.tag("受保护 · 不参与清理", "live", "shield")}</div></div>
          <div class="finding"><div class="f-icon">${UI.ic("shield")}</div><div class="grow"><div class="fw5">CodeLeveler 会话与控制记录</div><div class="secondary" style="font-size:12px">由 MuxLayer session_host 只读识别状态；会话/证据数据不在清理范围</div></div><div class="f-actions">${UI.tag("受保护", "live", "shield")}</div></div>
          <div class="finding"><div class="f-icon">${UI.ic("chat")}</div><div class="grow"><div class="fw5">外部 Agent（Cursor 等）</div><div class="secondary" style="font-size:12px">无法观察其活跃状态，统一标记为「无法确认」，不作为任何清理依据</div></div><div class="f-actions">${UI.tag("无法确认", "outline")}</div></div>
        </div></div>
        <div class="section"><div class="panel">
          <div class="panel-head">可按证据处理的开发遗留（只读提示）</div>
          <div class="finding"><div class="f-icon">${UI.ic("git")}</div><div class="grow"><div class="fw5">Agent 创建的临时 Worktree</div><div class="secondary" style="font-size:12px">不因「创建者是 Agent」而放宽规则；请在 Worktree 页面按合并证据与保护状态逐个确认</div></div><div class="f-actions"><button class="btn btn-sm" data-go="/dev/worktrees">前往 Worktree</button></div></div>
          <div class="finding"><div class="f-icon">${UI.ic("pkg")}</div><div class="grow"><div class="fw5">项目构建缓存（Rust 增量缓存等）</div><div class="secondary" style="font-size:12px">按项目规则处理，可在开发清理中批量选择</div></div><div class="f-actions"><button class="btn btn-sm" data-go="/dev">前往项目列表</button></div></div>
        </div></div>
      </div></div>`;
  }

  // ═══════════════════════ R1 基础磁盘占用 ═══════════════════════
  function DiskBasicView() {
    const st = M.state;
    const projects = M.devRootProjects();
    const total = M.sum(projects, (p) => p.total);
    const build = M.sum(projects, (p) => p.components.build);
    const cleanable = M.sum(projects.filter((p) => M.devEligible(p)), (p) => p.cleanable);
    const maxTotal = rowsTop(projects);
    const rows = projects.slice().sort((a, b) => b.total - a.total).map((p) => `
      <tr tabindex="0" role="button" data-action="diskbasic-project" data-id="${p.id}">
        <td><div class="namecell"><div class="grow"><div class="fw5 ellipsis">${M.esc(p.name)}</div><div class="sub mono ellipsis">${M.esc(p.path)}</div></div></div></td>
        <td><span class="tag outline">${M.esc(p.eco)}</span></td>
        <td class="right fw5">${M.fmt(p.total)}</td>
        <td class="right secondary">${M.fmt(p.components.build)}</td>
        <td><div class="mini-bars"><span class="mini-bar c2" style="width:${Math.max(2, Math.round((p.total / (maxTotal || 1)) * 100))}%"></span></div></td>
        <td class="right">${M.devEligible(p) ? `<span class="fw6">${M.fmt(p.cleanable)}</span>` : `<span class="muted">—</span>`}</td>
        <td>${M.devEligible(p) ? `<button class="btn btn-sm" data-action="diskbasic-clean" data-id="${p.id}">${UI.ic("broom")}去清理</button>` : `<span class="muted" style="font-size:11px">${p.eco !== "Rust" ? "后续阶段" : p.status === "building" ? "正在构建" : p.status === "protected" ? "受保护" : p.status === "unknown" ? "状态未知" : "—"}</span>`}</td>
      </tr>`).join("");
    const wtRepos = M.wtRepos().map((repo) => { const s = M.wtRepoSummary(repo); return `<div class="panel-row"><span class="fw5">${M.esc(repo)}</span><span class="muted" style="font-size:12px">${s.count} 个 Worktree</span><span class="grow"></span><span class="secondary">总占用 ${M.fmt(s.total)}</span><span class="secondary">可清理构建产物 ${M.fmt(s.buildCleanable)}</span><button class="btn btn-sm" data-go="/dev/worktrees">查看</button></div>`; }).join("");
    return `
      <div class="view-main"><div class="view-scroll" data-scroll="diskbasic">
        <div class="page-head"><div><h1>磁盘占用</h1><p>R1 基础分析：只展示已配置开发根目录下的项目与 Worktree 占用（示意数据，不是全盘扫描）。</p></div>
          <div class="actions"><button class="btn" data-go="/dev">${UI.ic("term")}开发清理</button></div>
        </div>
        <div class="section" style="padding-top:0;padding-bottom:10px">
          <div class="metric-cards">
            <div class="metric-card"><div class="n">${M.fmt(total)}</div><div class="l">开发目录总占用</div><div class="d">${projects.length} 个项目</div></div>
            <div class="metric-card"><div class="n">${M.fmt(build)}</div><div class="l">构建产物</div><div class="d">target / node_modules 等</div></div>
            <div class="metric-card"><div class="n">${M.fmt(cleanable)}</div><div class="l">当前可清理（R1）</div><div class="d">Rust 增量缓存</div></div>
            <div class="metric-card"><div class="n">${M.wtActive().length}</div><div class="l">Worktree</div><div class="d">${M.wtRepos().length} 个仓库</div></div>
          </div>
        </div>
        <div class="section" style="padding-bottom:8px"><div class="section-title">项目占用（按总占用排序）</div></div>
        <div class="table-wrap"><table class="tbl">
          <colgroup><col style="width:30%"/><col style="width:9%"/><col style="width:11%"/><col style="width:11%"/><col style="width:16%"/><col style="width:11%"/><col style="width:12%"/></colgroup>
          <thead><tr><th>项目</th><th>类型</th><th class="right">总占用</th><th class="right">构建产物</th><th>相对大小</th><th class="right">可清理（R1）</th><th>操作</th></tr></thead>
          <tbody>${rows || `<tr class="no-hover"><td colspan="7">${UI.empty("没有项目数据", "请先在开发清理中添加开发目录。")}</td></tr>`}</tbody>
        </table></div>
        <div class="section"><div class="section-title">Worktree 占用</div><div class="panel">${wtRepos}</div></div>
        <div class="section list-footnote"><span class="muted">R1 不提供全盘磁盘分析、大文件与重复文件；这些能力在后续阶段提供。</span></div>
      </div></div>`;
  }
  function rowsTop(projects) { return projects.reduce((m, p) => Math.max(m, p.total), 1); }

  window.VIEWS = window.VIEWS || {};
  Object.assign(window.VIEWS, { DevView, RustView, WorktreesView, CachesView, AgentsView, DiskBasicView, DevSubTabs });
})();