/* 其他视图：智能清理、应用卸载、磁盘分析/大文件/重复文件、历史、隔离区、设置、结果 */
(function () {
  "use strict";
  const M = window.M, UI = window.UI;
  const VIEWS = window.VIEWS = window.VIEWS || {};

  // ═══════════════════════ 智能清理 ═══════════════════════
  VIEWS.SmartView = function () {
    const st = M.state, sc = st.ui.smartScan, vol = st.data.volume;
    const usedPct = Math.round((vol.usedGb / vol.totalGb) * 100);
    const head = `
      <div class="view-scroll" data-scroll="smart">
        <div class="page-head">
          <div><h1>智能清理</h1><p>把系统清理、应用卸载与开发清理放在一个入口。默认只勾选来源明确、可自动重建的低风险缓存；不确定的内容不会被默认选中。</p></div>
          <div class="actions"><button class="btn" data-go="/settings">${UI.ic("settings")}扫描范围与保护规则</button></div>
        </div>`;
    const strip = `
        <div class="section" style="padding-top:0;padding-bottom:8px">
          <div class="volume-strip">
            <div class="grow">
              <div class="row" style="justify-content:space-between"><span class="lbl">磁盘空间</span><span class="secondary" style="font-size:12px">已用 ${vol.usedGb} GB · 可用 ${vol.freeGb} GB · 共 ${vol.totalGb} GB</span></div>
              <div class="progress" style="margin-top:6px" role="progressbar" aria-valuenow="${usedPct}" aria-valuemin="0" aria-valuemax="100" aria-label="磁盘已用 ${usedPct}%"><span style="width:${usedPct}%"></span></div>
            </div>
            <div class="vol-meta"><div><div class="lbl">上次扫描</div><div class="fw5">${st.settings.lastScanAt ? M.esc(st.settings.lastScanAt) : "尚未扫描"}</div></div>
            <div><div class="lbl">上次清理</div><div class="fw5">${st.settings.lastCleanupAt ? M.esc(st.settings.lastCleanupAt) : "暂无记录"}</div></div>
            <div class="quick-links"><button class="btn btn-sm" data-go="/dev">${UI.ic("term")}开发清理</button><button class="btn btn-sm" data-go="/apps">${UI.ic("app")}应用卸载</button></div></div>
          </div>
        </div>`;

    if (sc.phase === "scanning") {
      return `<div class="view-main">${head}${strip}
        <div class="section" style="padding-top:4px">
          <div class="scanning-box">
            <h2>正在扫描…</h2>
            <p class="secondary" style="margin:4px 0 12px">${M.esc(sc.phaseText || "正在统计扫描范围…")}</p>
            <div class="progress indeterminate" role="progressbar" aria-label="正在扫描"><span></span></div>
            <div class="scan-stats">
              <div><div class="n">${(sc.entries || 0).toLocaleString("en-US")}</div><div class="l">已处理条目</div></div>
              <div><div class="n">${M.fmt(sc.candidates || 0)}</div><div class="l">当前发现的候选（持续更新）</div></div>
              <div><div class="n">${sc.elapsedSec || 0} 秒</div><div class="l">已用时间</div></div>
              <div><div class="n">${st.demo === "permission" ? "3" : "0"}</div><div class="l">暂时无法访问的目录</div></div>
            </div>
            <div class="row" style="gap:10px"><button class="btn" data-action="smart-scan-cancel">${UI.ic("x")}取消扫描</button><span class="muted" style="font-size:12px">总量未知，不显示虚构百分比。取消不会改动任何文件。</span></div>
          </div>
          <div class="scan-scope-line muted">扫描范围：应用缓存 · 已确认归属的日志 · 旧安装包（Downloads）· 浏览器缓存 · 已卸载残留 · 归属不明文件 · 废纸篓 ${st.demo === "permission" ? "（部分目录权限不足）" : ""}</div>
        </div>
      </div></div>`;
    }

    if (sc.phase !== "results") {
      // idle
      return `<div class="view-main">${head}${strip}
        <div class="section" style="padding-top:4px">
          <div class="idle-card">
            <div class="grow">
              <div class="fw6" style="font-size:15px">尚未扫描</div>
              <p class="secondary" style="margin:4px 0 10px;max-width:560px">未扫描前不会显示任何“可清理容量”。扫描只读取文件元数据；不读取文件内容，不上传任何数据。默认仅勾选来源明确、可自动重建的低风险缓存。</p>
              <div class="row wrap" style="gap:8px">
                <button class="btn-primary" data-action="smart-scan-start">${UI.ic("search")}开始扫描</button>
                <button class="btn" data-go="/dev">${UI.ic("term")}直接进入开发清理</button>
                <button class="btn" data-go="/apps">${UI.ic("app")}应用卸载</button>
                <button class="btn" data-go="/settings">${UI.ic("settings")}调整扫描范围</button>
              </div>
            </div>
          </div>
          <div class="scope-line">
            <div class="scope-title">扫描范围（可在设置中调整）</div>
            <div class="scope-items">
              <span class="chip">应用缓存（未运行应用）</span><span class="chip">已确认归属的日志</span><span class="chip">旧安装包</span><span class="chip">浏览器缓存</span><span class="chip">已卸载残留</span><span class="chip">归属不明的临时文件/日志（默认不选）</span><span class="chip">废纸篓（需单独确认）</span>
            </div>
            <div class="scope-title" style="margin-top:12px">默认保护（不可关闭）</div>
            <div class="scope-items"><span class="chip chip-protect">${UI.ic("shield")}个人文档与照片</span><span class="chip chip-protect">${UI.ic("shield")}密钥与凭据（含 .env）</span><span class="chip chip-protect">${UI.ic("shield")}AI Agent 会话与记忆</span><span class="chip chip-protect">${UI.ic("shield")}正在使用 / 编译中 / 未确认归属的内容</span></div>
          </div>
        </div>
      </div></div>`;
    }

    // results
    if (st.demo === "empty") {
      return `<div class="view-main">${head}${strip}
        <div class="section" style="padding-top:0">${UI.empty("没有发现可清理内容", "在已选择的范围内没有命中任何可清理规则。可尝试重新扫描或调整扫描范围。", `<button class="btn" data-action="smart-scan-start">${UI.ic("refresh")}重新扫描</button><button class="btn" data-go="/settings">调整扫描范围</button>`)}</div>
      </div></div>`;
    }
    const groups = M.smartVisibleGroups();
    const stats = M.smartSelStats();
    const denied = st.demo === "permission";
    const groupHtml = groups.map((g) => {
      const selectable = g.id === "recommended" || g.id === "review";
      const eligibleItems = g.items.filter((i) => M.smartEligible(i));
      const selCount = eligibleItems.filter((i) => st.sel.smart[i.id]).length;
      const allSel = eligibleItems.length > 0 && selCount === eligibleItems.length;
      const someSel = selCount > 0 && !allSel;
      const groupSize = selectable ? M.sum(g.items, (i) => i.size || 0) : (g.id === "unreachable" ? null : M.sum(g.items, (i) => i.size || 0));
      const itemsHtml = g.items.map((it) => {
        const can = M.smartEligible(it);
        const actionLabel = it.action === "delete" ? "直接删除" : it.action === "quarantine" ? "移入隔离区" : it.action === "trash" ? "清空废纸篓" : "不参与清理";
        const actionTone = it.action === "delete" ? "live" : it.action === "trash" ? "bad" : "warn";
        return `<div class="item-row">
          ${can ? UI.cb(`data-check="smart-item" data-id="${M.esc(it.id)}"`, !!st.sel.smart[it.id], false, "选择 " + it.name) : `<span class="row-lock">${UI.ic(it.group === "unreachable" ? "alert" : "lock")}</span>`}
          <div class="grow" style="min-width:0">
            <div class="row wrap" style="gap:6px;align-items:center"><span class="fw5">${M.esc(it.name)}</span><span class="tag ${it.group === "recommended" ? "live" : it.group === "review" ? "warn" : "neutral"}">${M.esc(it.tag)}</span><span class="tag outline">${M.esc(actionLabel)}</span>${it.group === "protected" || it.group === "unreachable" ? `<span class="tag neutral">不参与清理</span>` : ""}</div>
            <div class="reason">${M.esc(it.reason)}</div>
            <div class="reason">影响：${M.esc(it.impact)} · 恢复：${M.esc(it.recoverable === "—" ? "不适用" : it.recoverable)}</div>
            <div class="path mono">${M.esc(it.path)}</div>
            ${UI.tech("规则与口径", `<p>规则：${M.esc(it.id)} · 动作：${M.esc(actionLabel)} · 估算基于分配大小并按 inode 去重；隔离区/废纸篓占用不计入已释放。</p>`)}
          </div>
          <div class="amt">${it.size == null ? `<span class="muted">—</span>` : M.fmt(it.size)}</div>
        </div>`;
      }).join("");
      return `<div class="panel smart-group" data-group="${g.id}">
        <div class="group-head">
          ${selectable ? `<input type="checkbox" class="cb" data-check="smart-group" data-id="${g.id}" ${allSel ? "checked" : ""} data-partial="${someSel}" ${eligibleItems.length === 0 ? "disabled" : ""} aria-label="选择${M.esc(g.title)}中可清理的项" />` : `<span class="row-lock">${UI.ic(g.id === "unreachable" ? "alert" : "lock")}</span>`}
          <span class="fw6">${M.esc(g.title)}</span>
          <span class="tag ${g.tone || "neutral"}">${g.id === "recommended" ? "默认已勾选" : g.id === "review" ? "默认未勾选" : "只读"}</span>
          <span class="hint muted">${M.esc(g.hint)}</span>
          <span class="grow"></span>
          <span class="secondary" style="font-size:12px">${groupSize == null ? `${g.items.length} 个目录` : M.fmt(groupSize)}</span>
        </div>
        ${itemsHtml || `<div class="empty" style="padding:18px">没有这一类项目</div>`}
      </div>`;
    }).join("");

    return `<div class="view-main">${head}
      ${denied ? `<div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("warn", "lock", `有 <b>3</b> 个目录因权限不足未扫描，<b>未计入容量</b>。MuxLayer 不会以管理员身份运行，也不强制申请完全磁盘访问权限。`, `<button class="btn btn-sm" data-action="open-permissions">查看受影响目录</button>`)}</div>` : ""}
      <div class="summary-strip">
        <div><div class="lbl">推荐直接释放（估算）</div><div class="big">${M.fmt(M.sum(M.smartVisibleGroups().find((g) => g.id === "recommended").items, (i) => i.size || 0))}</div></div>
        <div class="divider"></div>
        <div><div class="lbl">需要确认（隔离/清空后释放）</div><div class="big" style="font-size:18px">${M.fmt(M.sum(M.smartVisibleGroups().find((g) => g.id === "review").items, (i) => i.size || 0))}</div></div>
        <div class="divider"></div>
        <div style="max-width:330px"><div class="lbl">扫描了 ${st.data.smartScanMeta.entries.toLocaleString("en-US")} 个条目 · 用时 ${st.data.smartScanMeta.durationSec} 秒</div><div class="secondary" style="font-size:12px">估算基于分配大小并按文件身份去重（硬链接只计一次）；APFS 克隆/快照共享空间无法精确识别，实际释放可能更少。</div></div>
        <div class="actions"><button class="btn" data-action="smart-scan-start">${UI.ic("refresh")}重新扫描</button><button class="btn-primary" data-action="smart-open-plan" ${stats.count === 0 ? "disabled" : ""}>清理选中项…</button></div>
      </div>
        <div class="section" style="padding-top:12px">${groupHtml}</div>
        <div class="section list-footnote"><span class="muted">受保护与无法访问的内容只读展示；无法访问目录的容量显示为「—」且不计入任何合计。勾选“需要确认”项时会在确认弹窗中单独列出。</span></div>
      </div>
      <div class="action-bar" id="smart-action-bar">
        <span class="summary">已选 <b>${stats.count}</b> 项 · 直接释放 <b>${M.fmt(stats.deleteBytes)}</b>${stats.trashBytes ? ` · 清空废纸篓 <b>${M.fmt(stats.trashBytes)}</b>` : ""}${stats.quarBytes ? ` · 移入隔离区 <b>${M.fmt(stats.quarBytes)}</b>（未释放）` : ""}</span>
        <span class="spacer"></span>
        <span class="muted" style="font-size:11px">执行前逐项复核；已变化或被保护的项会被跳过</span>
        <button class="btn-primary" data-action="smart-open-plan" ${stats.count === 0 ? "disabled" : ""}>清理选中项…</button>
      </div>
    </div>`;
  };

  // ═══════════════════════ 应用卸载 ═══════════════════════
  VIEWS.AppsView = function () {
    const st = M.state, f = st.filters.apps, ui = st.ui;
    const tab = f.tab;
    const tabs = `<div class="segmented"><button type="button" class="${tab === "installed" ? "on" : ""}" data-action="apps-tab" data-id="installed" aria-pressed="${tab === "installed"}">已安装应用</button><button type="button" class="${tab === "leftover" ? "on" : ""}" data-action="apps-tab" data-id="leftover" aria-pressed="${tab === "leftover"}">已卸载残留</button></div>`;
    const head = `
      <div class="view-scroll" data-scroll="apps">
        <div class="page-head">
          <div><h1>应用卸载</h1><p>应用本体、可再生缓存、个人数据、共享数据与无法确认的内容分开呈现；每条关联都有归属证据与风险等级。系统应用、当前应用与凭据类应用受保护。</p></div>
          <div class="actions">${UI.tag("不需要管理员权限", "outline", "info")}</div>
        </div>`;
    if (tab === "leftover") {
      const list = st.data.leftovers;
      let totalSel = 0, totalBytes = 0; const selItems = [];
      list.forEach((l) => { const s = M.leftoverSelStats(l); totalSel += s.count; totalBytes += s.bytes; selItems.push(...s.items); });
      const panels = list.map((l) => `
        <div class="panel" style="margin-bottom:10px">
          <div class="panel-head"><span class="icon-tile app">${M.esc(l.icon)}</span><span>${M.esc(l.name)}</span><span class="tag warn">${M.esc(l.tag)}</span><span class="hint">${M.esc(l.last)}</span></div>
          ${(l.leftovers || []).length ? (l.leftovers.map((it) => `<div class="item-row">
            ${UI.cb(`data-check="leftover-item" data-id="${M.esc(it.id)}"`, !!st.sel.leftover[it.id], false, "选择 " + it.name)}
            <div class="grow" style="min-width:0"><div class="fw5">${M.esc(it.name)} <span class="tag outline">${M.esc(it.section)}</span></div><div class="reason mono">${M.esc(it.path)}</div><div class="reason"><span class="evidence ${it.ev}">${M.esc(it.evidence)}</span>${it.ev === "heuristic" ? ` <span class="tag warn">默认不选 · 建议保留</span>` : ""}</div></div>
            <div class="amt">${M.fmt(it.size)}</div></div>`).join("")) : `<div class="empty" style="padding:16px">已无残留项</div>`}
        </div>`).join("");
      return `<div class="view-main">${head}
        <div class="subtabs">${tabs}<span class="spacer" style="flex:1"></span><div class="searchbox">${UI.ic("search")}<input id="apps-q" data-input="apps-q" placeholder="搜索应用…" value="${M.esc(f.q)}" aria-label="搜索已卸载残留" /></div></div>
        <div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("warn", "alert", `已卸载残留无法 100% 证明“确实无主”：可能来自未挂载外置盘、被移动的应用或同名其他版本。默认全部不勾选；启发式项需逐项确认。`)}</div>
        <div class="section" style="padding-top:0">${panels || UI.empty("没有发现已卸载残留", "已卸载应用若仍留有精确 Bundle ID 目录或名称相似目录，会在此列出。")}</div>
      </div>
      ${totalSel > 0 ? `<div class="action-bar"><span class="summary">已选 <b>${totalSel}</b> 项 · 预计移入隔离区 <b>${M.fmt(totalBytes)}</b>（尚未释放空间；可恢复）</span><span class="spacer"></span><button class="btn" data-action="leftover-clear-sel">取消选择</button><button class="btn-primary" data-action="leftover-open-plan">移入隔离区…</button></div>` : ""}
      </div>`;
    }
    const list = M.appsList("installed");
    const batch = M.appsBatchStats();
    const visibleIds = new Set(list.map((a) => a.id));
    const hiddenSel = batch.selected.filter((a) => !visibleIds.has(a.id));
    const anyFilter = f.q || f.type !== "all" || f.sort !== "size";
    const rows = list.map((a) => {
      const can = M.appsBatchEligible(a);
      const checked = can && !!st.sel.appsBatch[a.id];
      const statusTone = a.running ? "wait" : a.system || a.self || a.protected ? "bad" : a.official ? "warn" : "neutral";
      return `<tr tabindex="0" role="button" data-action="apps-open" data-id="${a.id}" class="${ui.appSel === a.id ? "selected" : ""}" aria-label="查看应用 ${M.esc(a.name)}">
        <td class="checkcell">${UI.cb(`data-check="apps-batch" data-id="${a.id}"`, checked, !can, "批量选择 " + a.name)}</td>
        <td><div class="namecell">${UI.iconTile(a.icon, "app")}<div class="grow"><div class="fw5 ellipsis">${M.esc(a.name)}</div><div class="sub ellipsis">${M.esc(a.dev)} · v${M.esc(a.ver)}</div><div class="sub"><span class="tag outline">${M.esc(a.source)}</span></div></div></div></td>
        <td class="right"><div class="fw5">${M.fmt(a.total)}</div><div class="sub">本体 ${M.fmt(M.mb(a.bundle))} / 关联 ${M.fmt(a.confirmedAssoc)}</div></td>
        <td>${a.running ? `<span class="row-inline"><span class="dot wait"></span>运行中</span>` : `<span class="row-inline"><span class="dot neutral"></span>未运行</span>`}</td>
        <td class="secondary">${M.esc(a.last)}</td>
        <td><span class="tag ${statusTone}">${M.esc(a.tag)}</span>${!can && a.batchReason ? `<div class="sub muted">${M.esc(a.batchReason)}</div>` : ""}</td>
      </tr>`;
    }).join("");
    return `<div class="view-main">${head}
      <div class="subtabs">${tabs}<span class="spacer" style="flex:1"></span>
        <div class="searchbox">${UI.ic("search")}<input id="apps-q" data-input="apps-q" placeholder="搜索应用、开发者或路径…" value="${M.esc(f.q)}" aria-label="搜索应用" /></div>
        ${UI.select("apps-type", f.type, [["all", "全部类型"], ["normal", "普通应用"], ["electron", "Electron"], ["appstore", "App Store"], ["brew", "Homebrew"], ["official", "需官方卸载"], ["shared", "共享数据"], ["password", "凭据类（受保护）"], ["system", "系统应用"], ["self", "当前应用"]], 'data-change="apps-type" aria-label="按应用类型筛选"')}
        ${UI.select("apps-sort", f.sort, [["size", "按总占用排序"], ["name", "按名称排序"], ["recent", "按最近使用排序"]], 'data-change="apps-sort" aria-label="应用排序方式"')}
        ${anyFilter ? `<button class="btn btn-sm" data-action="apps-clear-filters">清除筛选</button>` : ""}
      </div>
      <div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("info", "shield", `批量选择只包含可安全卸载的应用：<b>正在运行（${batch.skipRunning}）、受保护（${batch.skipProtected}）、需官方卸载程序（${batch.skipOfficial}）</b>的应用不能勾选，并会说明原因。`)}</div>
      ${hiddenSel.length ? `<div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("info", "info", `另有 <b>${hiddenSel.length}</b> 个已选应用被当前筛选隐藏，仍会进入批量卸载计划。`, `<button class="btn btn-sm" data-action="apps-clear-filters">查看全部</button><button class="btn btn-sm" data-action="apps-deselect-hidden">取消隐藏选择</button>`)}</div>` : ""}
      <div class="table-wrap">
        <table class="tbl apps-table">
          <colgroup><col style="width:34px"/><col style="width:30%"/><col style="width:15%"/><col style="width:12%"/><col style="width:11%"/><col style="width:22%"/></colgroup>
          <thead><tr>
            <th><input type="checkbox" class="cb" id="apps-select-all" data-change="apps-select-all" ${list.length > 0 && list.filter(M.appsBatchEligible).length > 0 && list.filter(M.appsBatchEligible).every((a) => st.sel.appsBatch[a.id]) ? "checked" : ""} data-partial="${list.filter(M.appsBatchEligible).some((a) => st.sel.appsBatch[a.id]) && !list.filter(M.appsBatchEligible).every((a) => st.sel.appsBatch[a.id])}" ${list.filter(M.appsBatchEligible).length === 0 ? "disabled" : ""} aria-label="全选当前可批量卸载的应用" title="全选当前可批量卸载的应用" /></th>
            <th>应用 / 开发者 / 版本 / 来源</th><th class="right">总占用（本体 / 关联）</th><th>运行状态</th><th>最近使用</th><th>说明</th>
          </tr></thead>
          <tbody>${rows || `<tr class="no-hover"><td colspan="6">${UI.empty("没有匹配的应用", "清理搜索或筛选条件后再试。", anyFilter ? `<button class="btn" data-action="apps-clear-filters">清除筛选</button>` : "")}</td></tr>`}</tbody>
        </table>
      </div>
      <div class="section list-footnote"><span class="muted">数据为示意。最近使用时间来自系统元数据，不可用时显示「未知」，不伪造。点击行查看关联文件与卸载模式。</span></div>
      </div>
      ${batch.count > 0 ? `<div class="action-bar" id="apps-batch-bar">
        <span class="summary">已选 <b>${batch.count}</b> 个应用 · 将卸载 <b>${batch.count}</b> 个应用本体 · 共 <b>${batch.items.length}</b> 项 · 移入隔离区 <b>${M.fmt(batch.bytes)}</b>（尚未释放空间）</span>
        <span class="spacer"></span>
        <button class="btn" data-action="apps-batch-clear">取消选择</button>
        <button class="btn-primary" data-action="apps-batch-open-plan">批量卸载计划…</button>
      </div>` : ""}
    </div>`;
  };

  VIEWS.AppInspector = function () {
    const st = M.state, app = st.data.apps.find((a) => a.id === st.ui.appSel);
    if (!app) return "";
    const mode = M.appMode(app);
    const stats = M.appSelStats(app);
    const secs = M.appSectionsView(app);
    const selectable = !app.system && !app.self && !app.protected;
    const actionLabel = stats.count === 0 ? "卸载选中项…" : stats.bundleSelected ? (mode === "depth" ? "深度卸载选中项…" : mode === "custom" ? "卸载选中项…" : "卸载选中项…") : "清理相关文件…";
    if (app.installed === false) return "";
    if (app.running) { /* running apps still show inspector but items disabled */ }
    const modeBar = selectable ? `<div class="section" style="padding:10px 16px 6px;border-bottom:1px solid var(--border)">
      ${UI.seg([["normal", "普通卸载"], ["depth", "深度卸载"], ["custom", "自定义卸载"]], mode, "app-mode")}
      <div class="sub muted" style="margin-top:6px">${mode === "normal" ? "仅清理应用本体，保留全部个人数据。" : mode === "depth" ? "勾选应用本体与缓存/日志；个人数据默认不勾选。" : "逐项自定义；默认只勾选应用本体。"}</div>
    </div>` : "";
    const sectionsHtml = secs.map((s) => {
      const items = s.items.filter((it) => !it.cleaned && (it.size > 0 || it.kind === "bundle" || it.kind === "official") || (it.cleaned && it.kind === "bundle"));
      if (!items.length) return "";
      const total = M.sum(items.filter((it) => it.size > 0), (it) => it.size);
      const defOn = items.filter((it) => it.allowed && M.appDefaultItem(app, it, mode)).length;
      const evidenceRows = items.map((it) => `<div class="tech-ev"><div><b>${M.esc(it.name)}</b><div class="mono">${M.esc(it.path)}</div></div><span class="evidence ${it.ev}">${M.esc(it.evidence)}</span><span class="secondary">${M.esc(it.tier)}</span><span class="secondary">${M.esc(it.impact)}</span></div>`).join("");
      return `<div class="insp-section">
        <div class="row" style="gap:6px;margin-bottom:4px"><span class="fw6" style="font-size:12px">${M.esc(s.title)}</span><span class="muted" style="font-size:11px">${items.length} 个文件 · ${M.fmt(total)}</span>${s.id !== "bundle" && s.id !== "shared" ? `<span class="tag outline" style="margin-left:auto">${defOn ? `默认勾选 ${defOn} 项` : "默认不勾选"}</span>` : ""}</div>
        ${s.hint ? `<div class="sub muted" style="margin-bottom:4px">${M.esc(s.hint)}</div>` : ""}
        ${items.map((it) => `
        <div class="assoc-row">
          ${UI.cb(`data-check="app-item" data-id="${M.esc(it.id)}"`, it.checked, !it.allowed, it.name)}
          <div class="grow" style="min-width:0">
            <div class="a-name">${M.esc(it.name)} ${it.allowed ? "" : `<span class="tag outline">${M.esc(it.statusLabel || "不可操作")}</span>`}</div>
            <div class="a-path">${M.esc(it.risk)}</div>
            <div class="a-path">${M.esc(it.impact)}</div>
            ${it.tier !== "bundle" ? `<div class="row wrap" style="gap:4px;margin-top:3px"><span class="evidence ${it.ev}">${M.esc(it.evidence.split("（")[0])}</span><span class="tag ${it.tier === "D 应用数据" ? "warn" : it.tier === "共享" ? "bad" : it.tier === "不确定" ? "warn" : it.tier === "A 可再生" ? "live" : "neutral"}">${M.esc(it.tier)}</span></div>` : ""}
          </div>
          <div class="a-side"><span class="fw5">${it.kind === "official" ? "—" : M.fmt(it.size)}</span></div>
        </div>`).join("")}
        ${UI.tech("归属证据与技术详情", evidenceRows)}
      </div>`;
    }).join("");
    const notes = [];
    if (app.running) notes.push(UI.notice("warn", "alert", "应用正在运行，请先退出后再卸载或清理相关文件（当前不可选择任何项）。"));
    if (app.system) notes.push(UI.notice("bad", "shield", "系统应用受保护，不可卸载。"));
    if (app.self) notes.push(UI.notice("bad", "shield", "当前正在运行的 MuxLayer：禁止卸载自身。"));
    if (app.protected) notes.push(UI.notice("warn", "shield", `受保护：${M.esc(app.protectedReason || "凭据类应用")}。不参与批量卸载，也不提供项目级清理。`));
    if (app.official) notes.push(UI.notice("info", "info", `检测到官方卸载程序。${app.running ? "请先退出应用后使用官方卸载流程。" : "应用本体需通过官方卸载流程移除；这里仅可清理缓存与日志，删除应用本体不代表驱动/系统扩展已卸载。"}`, `<button class="btn btn-sm" data-action="app-open-official" data-id="${app.id}">打开官方卸载程序（示意）</button>`));
    if (app.sharedKey) notes.push(UI.notice("warn", "shield", `与 ${app.sharedWith.join("、")} 共用 Group Container：共享容器禁止删除，不会随本应用移除。`));
    if (stats.count === 0) notes.push(UI.notice("info", "info", "未选择任何项目：不会执行操作。"));
    return `
      <aside class="inspector" aria-label="应用详情">
        <div class="inspector-head">
          ${UI.iconTile(app.icon || app.name.slice(0, 2), "app")}
          <div class="grow" style="padding-top:1px"><h2>${M.esc(app.name)}</h2><div class="sub">${M.esc(app.dev)}</div></div>
          <button class="btn-ghost btn btn-sm" data-action="close-inspector" aria-label="关闭应用详情">${UI.ic("x")}</button>
        </div>
        ${modeBar}
        <div class="inspector-body">
          <div class="insp-section">
            <div class="row wrap" style="gap:5px;margin-bottom:8px"><span class="tag outline">${M.esc(app.source)}</span>${UI.tag(app.statusTag, app.running ? "wait" : app.system || app.self || app.protected ? "bad" : app.official ? "warn" : "neutral")}${app.official ? `<span class="tag warn">${UI.ic("info")}官方卸载程序</span>` : ""}</div>
            ${UI.kv([
              ["安装位置", `<span class="mono" style="font-size:11px">${M.esc(app.path)}</span>`],
              ["版本", M.esc(app.ver)],
              ["Bundle ID", `<span class="mono" style="font-size:11px">com.muxlayer.demo.${M.esc(app.id)}</span>`],
              ["最近使用", M.esc(app.last)],
              ["总占用", `<b>${M.fmt(app.total)}</b> <span class="muted">（本体 ${M.fmt(M.mb(app.bundle))} + 已确认关联 ${M.fmt(app.confirmedAssoc)}）</span>`],
              ["共享 / 无法确认", `${app.sharedKey ? `共享容器 ${M.fmt(app.sharedSize)}（禁止删除）` : "无共享容器"}${app.uncertainSize ? ` · 无法确认 ${M.fmt(app.uncertainSize)}（默认不选）` : ""}`],
            ])}
          </div>
          ${notes.map((n) => `<div class="insp-section">${n}</div>`).join("")}
          ${sectionsHtml || `<div class="insp-section">${UI.empty("没有可列出的关联文件", "仅显示应用本体。")}</div>`}
          <div class="insp-section">${UI.tech("卸载机制说明", `<p>卸载 = 将选中项移入隔离区（同卷重命名，不立即释放空间）；清空隔离区后才释放。移除前逐项复核文件身份；个人数据（偏好、沙盒容器、Application Support、聊天记录等）默认不勾选；钥匙串条目永不触碰；系统级项目需要管理员权限，将跳过并说明。</p>`)}</div>
        </div>
        <div class="insp-foot" style="flex-direction:column;align-items:stretch;gap:8px">
          <div class="row" style="justify-content:space-between"><span class="secondary" style="font-size:12px">已选 <b>${stats.count}</b> 项 · ${M.fmt(stats.bytes)} ${stats.count ? "· 移入隔离区（尚未释放空间）" : ""}</span>${!stats.bundleSelected && stats.count > 0 ? `<span class="tag warn">仅清理相关文件</span>` : stats.bundleSelected ? `<span class="tag outline">${mode === "depth" ? "深度卸载" : mode === "custom" ? "自定义" : "普通卸载"}</span>` : ""}</div>
          <div class="row wrap" style="gap:6px">
            <button class="btn-primary btn-sm" data-action="app-open-plan" ${stats.count === 0 ? "disabled" : ""}>${M.esc(actionLabel)}</button>
            <button class="btn btn-sm" data-action="open-in-finder">${UI.ic("folder")}Finder</button>
            <button class="btn btn-sm" data-action="app-protect" data-id="${app.id}">${UI.ic("shield")}保护</button>
          </div>
        </div>
      </aside>`;
  };

  // ═══════════════════════ 磁盘分析 ═══════════════════════
  VIEWS.DiskView = function () {
    const st = M.state, ui = st.ui, data = st.data;
    const { node, trail } = M.diskNodeAt(ui.diskPath);
    const kids = M.diskChildren(node);
    const total = node.size || 0;
    const allKids = node.children || [];
    const kinds = data.diskKinds;
    const kindChips = `<button class="chip toggle ${ui.diskKind === "all" ? "on" : ""}" data-action="disk-kind" data-id="all" aria-pressed="${ui.diskKind === "all"}">全部</button>` + Object.keys(kinds).filter((k) => k !== "group" && k !== "root" && k !== "unreachable").map((k) => `<button class="chip toggle ${ui.diskKind === k ? "on" : ""}" data-action="disk-kind" data-id="${k}" aria-pressed="${ui.diskKind === k}">${M.esc(kinds[k].label)}</button>`).join("");
    const rows = kids.map((k) => `<tr tabindex="0" role="button" data-action="disk-drill" data-id="${k.origIndex}" class="no-hover">
        <td><div class="namecell"><span class="icon-tile">${UI.ic(k.kind === "cache" ? "box" : k.kind === "dev" ? "term" : k.kind === "personal" ? "file" : k.kind === "system" ? "shield" : "folder")}</span><span class="ellipsis fw5">${M.esc(k.name)}</span>${k.protected ? `<span class="tag live">${UI.ic("shield")}受保护</span>` : ""}${k.kind === "unreachable" ? `<span class="tag warn">无法访问</span>` : ""}</div></td>
        <td class="right fw5">${k.size == null ? `<span class="muted">—</span>` : M.fmt(k.size)}</td>
        <td class="right secondary">${k.size == null ? "—" : M.pct(k.size, total) + "%"}</td>
        <td><div class="mini-bars">${k.size == null ? "" : UI.bar(M.pct(k.size, kids[0] && kids[0].size ? kids[0].size : 1) , "c" + (Math.min(5, kids.indexOf(k) + 1)))}</div></td>
        <td class="nowrap"><button class="btn btn-sm" data-action="disk-open-finder">${UI.ic("folder")}Finder</button> <button class="btn btn-sm" data-action="disk-clean-entry" data-kind="${M.esc(k.kind)}" data-name="${M.esc(k.name)}">${UI.ic("broom")}清理入口</button></td>
      </tr>`).join("");
    const denom = kids.find((k) => k.size > 0) ? kids.find((k) => k.size > 0).size : 1;
    const cloned = rows.replace(/style="width:0%"/g, 'style="width:2%"'); // avoid 0 width
    return `<div class="view-main"><div class="view-scroll" data-scroll="disk">
      <div class="page-head">
        <div><h1>磁盘分析</h1><p>回答「空间去哪了」：分配大小与占比按目录下钻；APFS 克隆、快照与共享空间无法精确识别时会明确标注。分析只读，清理入口会转到对应清理流程，不会直接删除。</p></div>
        <div class="actions">${UI.tag("Macintosh HD · APFS", "outline", "drive")}<span class="secondary" style="font-size:12px">可用 ${data.volume.freeGb} GB / ${data.volume.totalGb} GB</span></div>
      </div>
      <div class="subtabs">
        ${UI.seg([["treemap", "磁盘分析"], ["large", "大文件"], ["duplicates", "重复文件"]].map(([k, l]) => [k, l]), "treemap", "__disknav").replace(/data-action="__disknav"/g, "")}
      </div>`;
  };

  // 上面的 seg 处理不便，改为显式导航按钮
  VIEWS.DiskView = function () {
    const st = M.state, ui = st.ui, data = st.data;
    const { node, trail } = M.diskNodeAt(ui.diskPath);
    const kids = M.diskChildren(node);
    const total = node.size || 0;
    const kinds = data.diskKinds;
    const denom = kids.find((k) => k.size > 0) ? kids.find((k) => k.size > 0).size : 1;
    const kindChips = `<button class="chip toggle ${ui.diskKind === "all" ? "on" : ""}" data-action="disk-kind" data-id="all" aria-pressed="${ui.diskKind === "all"}">全部</button>` + Object.keys(kinds).filter((k) => !["group", "root", "unreachable"].includes(k)).map((k) => `<button class="chip toggle ${ui.diskKind === k ? "on" : ""}" data-action="disk-kind" data-id="${k}" aria-pressed="${ui.diskKind === k}">${M.esc(kinds[k].label)}</button>`).join("");
    const navSeg = `<div class="segmented"><button type="button" class="on" data-go="/disk">磁盘分析</button><button type="button" data-go="/disk/large">大文件</button><button type="button" data-go="/disk/duplicates">重复文件</button></div>`;
    const rows = kids.map((k, idx) => `<tr tabindex="0" role="button" data-action="disk-drill" data-id="${k.origIndex}">
        <td><div class="namecell"><span class="icon-tile">${UI.ic(k.kind === "cache" ? "box" : k.kind === "dev" ? "term" : k.kind === "personal" ? "file" : k.kind === "system" ? "shield" : "folder")}</span><span class="ellipsis fw5">${M.esc(k.name)}</span>${k.protected ? `<span class="tag live">${UI.ic("shield")}受保护</span>` : ""}${k.kind === "unreachable" ? `<span class="tag warn">无法访问</span>` : ""}</div></td>
        <td class="right fw5">${k.size == null ? `<span class="muted">—</span>` : M.fmt(k.size)}</td>
        <td class="right secondary">${k.size == null ? "—" : M.pct(k.size, total) + "%"}</td>
        <td><div class="mini-bars">${k.size == null ? "" : UI.bar(Math.max(2, Math.round((k.size / denom) * 100)), "c" + Math.min(5, idx + 1))}</div></td>
        <td class="nowrap"><button class="btn btn-sm" data-action="disk-open-finder">${UI.ic("folder")}Finder</button> <button class="btn btn-sm" data-action="disk-clean-entry" data-kind="${M.esc(k.kind)}" data-name="${M.esc(k.name)}">${UI.ic("broom")}清理入口</button></td>
      </tr>`).join("");
    const crumbs = trail.map((n, i) => `${i ? UI.ic("chev-r") : ""}<button type="button" data-action="disk-crumb" data-id="${i}" class="${i === trail.length - 1 ? "cur" : ""}" ${i === trail.length - 1 ? `aria-current="page"` : ""}>${M.esc(n.name)}</button>`).join("");
    const logical = node.size == null ? null : Math.round(node.size * 1.06);
    return `<div class="view-main"><div class="view-scroll" data-scroll="disk">
      <div class="page-head">
        <div><h1>磁盘分析</h1><p>回答「空间去哪了」：分配大小与占比按目录下钻；APFS 克隆、快照与共享空间无法精确识别时会明确标注。分析只读，清理入口会转到对应清理流程，不会直接删除。</p></div>
        <div class="actions">${UI.tag("Macintosh HD · APFS", "outline", "drive")}<span class="secondary" style="font-size:12px">可用 ${data.volume.freeGb} GB / ${data.volume.totalGb} GB</span></div>
      </div>
      <div class="subtabs">${navSeg}<span class="spacer" style="flex:1"></span>
        ${UI.seg([["treemap", "矩形图"], ["list", "仅列表"]], ui.diskView, "disk-view")}
        <span class="muted" style="font-size:12px">当前目录 ${node.size == null ? "无法访问" : M.fmt(total)} · ${kids.length} 个子项</span>
      </div>
      <div class="section" style="padding-top:0;padding-bottom:8px"><div class="row wrap" style="gap:6px"><span class="muted" style="font-size:12px">类型筛选</span>${kindChips}</div></div>
      <div class="section" style="padding-top:0">
        <div class="crumbs" style="margin-bottom:10px">${crumbs}<span class="spacer" style="flex:1"></span><button class="btn btn-sm" data-action="disk-rescan">${UI.ic("search")}扫描此目录…</button></div>
        ${node.size == null ? UI.notice("warn", "lock", "该目录无法访问（权限不足）。其容量未知，未计入任何合计。") : ""}
        ${node.children && kids.length ? `
        <div class="row" style="gap:14px;align-items:flex-start">
          <div class="grow" style="min-width:0">
            <div class="stackbar" style="height:18px;margin-bottom:8px" aria-label="子项占比">${kids.filter((k) => k.size > 0).map((k, i) => `<span class="c${Math.min(5, i + 1)}" style="width:${Math.max(1, M.pct(k.size, total))}%" title="${M.esc(k.name)} ${M.fmt(k.size)}"></span>`).join("")}</div>
            ${ui.diskView === "treemap" ? `<div id="treemap" class="treemap" aria-label="目录矩形图"></div>` : `<div class="panel"><div class="panel-row"><span class="secondary">已切换为列表视图；下方表格按分配大小排序。可随时切回矩形图。</span></div></div>`}
          </div>
          <div style="width:250px;flex:none"><div class="panel" style="padding:10px 11px">
            <div class="fw6" style="margin-bottom:6px;font-size:12px">${M.esc(node.name)}</div>
            ${UI.kv([["分配大小", node.size == null ? "无法访问" : `<b>${M.fmt(node.size)}</b>`], ["逻辑大小", logical == null ? "—" : `${M.fmt(logical)}（估算）`], ["子项", String(kids.length)], ["文件系统", "APFS · 共享块未知"]])}
            <div class="notice info" style="margin-top:8px"><div style="font-size:11px">${UI.ic("info")} APFS 克隆与本地快照共享的空间无法从用户态精确计算，估算可能偏大；不可访问目录不计入容量。</div></div>
          </div></div>
        </div>` : UI.empty("此目录没有可显示的子项", "目录为空，或当前类型筛选排除了全部子项。")}
      </div>
      ${node.children && kids.length ? `<div class="table-wrap"><table class="tbl disk-table">
        <colgroup><col style="width:34%"/><col style="width:12%"/><col style="width:9%"/><col style="width:23%"/><col style="width:22%"/></colgroup>
        <thead><tr><th>目录</th><th class="right">分配大小</th><th class="right">占比</th><th>相对大小</th><th>操作</th></tr></thead>
        <tbody>${rows}</tbody>
      </table></div>` : ""}
      <div class="section list-footnote"><span class="muted">数据为示意。点击目录下钻；「清理入口」跳转到对应清理页，不会直接删除；「无法访问」目录容量未知，不计入任何合计。</span></div>
    </div></div>`;
  };

  // ═══════════════════════ 大文件 / 重复文件 ═══════════════════════
  VIEWS.LargeFilesView = function () {
    const st = M.state, f = st.filters.large, ui = st.ui;
    let list = M.largeVisible();
    if (f.type !== "all") list = list.filter((x) => x.kind === f.type);
    if (f.sort === "name") list = list.slice().sort((a, b) => a.name.localeCompare(b.name)); else list = list.slice().sort((a, b) => b.size - a.size);
    const stats = M.largeSelStats();
    const kinds = Array.from(new Set(M.state.data.largeFiles.map((x) => x.kind)));
    const navSeg = `<div class="segmented"><button type="button" data-go="/disk">磁盘分析</button><button type="button" data-go="/disk/large" class="on">大文件</button><button type="button" data-go="/disk/duplicates">重复文件</button></div>`;
    const rows = list.map((lf) => `<tr class="no-hover">
      <td class="checkcell">${UI.cb(`data-check="large-item" data-id="${M.esc(lf.id)}"`, !!st.sel.large[lf.id], lf.protected, lf.name)}</td>
      <td><div class="fw5">${M.esc(lf.name)}</div><div class="sub mono" style="overflow-wrap:anywhere" title="${M.esc(lf.path)}">${M.esc(lf.path)}</div></td>
      <td class="right fw5">${M.fmt(lf.size)}</td>
      <td class="secondary">${M.esc(lf.kind)}</td>
      <td class="secondary">${M.esc(lf.time)}</td>
      <td><span class="tag ${lf.tone}">${M.esc(lf.tag)}</span>${lf.protected ? ` <span class="tag neutral">${UI.ic("lock")}不可选</span>` : ""}</td>
      <td class="nowrap">${lf.protected ? `<span class="muted" style="font-size:11px">已保护</span>` : `<button class="btn btn-sm" data-action="large-protect" data-id="${lf.id}">${UI.ic("shield")}保护</button>`} <button class="btn btn-sm" data-action="open-in-finder">${UI.ic("folder")}Finder</button></td>
    </tr>`).join("");
    return `<div class="view-main"><div class="view-scroll" data-scroll="large">
      <div class="page-head"><div><h1>大文件</h1><p>按大小和类型列出大文件；<b>大文件不等于垃圾文件</b>：文件很大、很旧、位于 Downloads 或存在同名副本都不能单独作为删除依据。默认不勾选任何项。</p></div><div class="actions">${UI.tag("默认不勾选任何项", "warn", "alert")}</div></div>
      <div class="subtabs">${navSeg}<span class="spacer" style="flex:1"></span>
        ${UI.select("large-type", f.type, [["all", "全部类型"]].concat(kinds.map((k) => [k, k])), 'data-change="large-type" aria-label="按文件类型筛选"')}
        ${UI.select("large-sort", f.sort, [["size", "按大小降序"], ["name", "按名称排序"]], 'data-change="large-sort" aria-label="大文件排序"')}
      </div>
      <div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("info", "info", "被标记为受保护的文件（应用数据、虚拟机磁盘、云同步占位、候选发布版本）不可勾选；选中文件将移入隔离区（未释放空间，清空隔离区后才释放）。")}</div>
      <div class="table-wrap"><table class="tbl">
        <colgroup><col style="width:34px"/><col style="width:32%"/><col style="width:10%"/><col style="width:11%"/><col style="width:11%"/><col style="width:17%"/><col style="width:19%"/></colgroup>
        <thead><tr><th></th><th>文件</th><th class="right">大小</th><th>类型</th><th>修改时间</th><th>标记</th><th>操作</th></tr></thead>
        <tbody>${rows || `<tr class="no-hover"><td colspan="7">${UI.empty("没有符合条件的文件", "调整类型筛选后再试。")}</td></tr>`}</tbody>
      </table></div>
      <div class="section list-footnote"><span class="muted">数据为示意。已移入隔离区的文件不再出现在此列表；可在隔离区查看或恢复。</span></div>
    </div>
    ${stats.count > 0 ? `<div class="action-bar"><span class="summary">已选 <b>${stats.count}</b> 个文件 · <b>${M.fmt(stats.bytes)}</b> 移入隔离区（尚未释放空间）</span><span class="spacer"></span><button class="btn" data-action="large-clear-sel">取消选择</button><button class="btn-primary" data-action="large-open-plan">移入隔离区…</button></div>` : ""}
    </div>`;
  };

  VIEWS.DupView = function () {
    const st = M.state, ui = st.ui;
    const stats = M.dupSelectedStats();
    const selCount = stats.count;
    const navSeg = `<div class="segmented"><button type="button" data-go="/disk">磁盘分析</button><button type="button" data-go="/disk/large">大文件</button><button type="button" data-go="/disk/duplicates" class="on">重复文件</button></div>`;
    const groupsHtml = st.data.dupGroups.map((g) => {
      const keep = M.dupKeepIndex(g);
      const copies = g.copies.filter((c) => !c.removed);
      if (g.hardlink) {
        return `<div class="panel" style="margin-bottom:10px"><div class="panel-head"><span class="fw6">${M.esc(g.title)}</span><span class="tag neutral">硬链接 · 不是重复文件</span><span class="hint">${copies.length} 个路径指向同一文件（硬链接）</span><span class="grow"></span><span class="tag outline">不释放空间</span></div>${copies.map((c) => `<div class="item-row"><span class="row-lock">${UI.ic("info")}</span><div class="grow"><div class="fw5">${M.esc(c.path.split("/").pop())} <span class="tag outline">硬链接</span></div><div class="path mono">${M.esc(c.path)}</div><div class="reason">${M.esc(c.note)}</div></div><div class="amt">${M.fmt(g.size)}</div></div>`).join("")}<div class="sub muted" style="padding:0 12px 10px">${M.esc(g.note)}</div></div>`;
      }
      const removable = M.dupRemovable(g);
      const selectedInGroup = removable.filter((c) => st.sel.dupSel[c.id]).length;
      const estGroup = selectedInGroup * g.size;
      return `<div class="panel" style="margin-bottom:10px" data-dup-group="${g.id}">
        <div class="panel-head"><span class="fw6">${M.esc(g.title)}</span><span class="hint">${copies.length} 份 · 每份 ${M.fmt(g.size)}</span><span class="grow"></span><span class="tag ${removable.length ? "warn" : "neutral"}">${removable.length ? `可移除 ${removable.length} 份 · 预计 ${M.fmt(estGroup)}` : "已保留唯一副本"}</span></div>
        <div class="sub muted" style="padding:6px 12px 0">${M.esc(g.note)}</div>
        ${g.copies.filter((c) => !c.removed).map((c) => {
          const idx = g.copies.indexOf(c);
          const isKeep = idx === keep;
          const isProt = !!c.protected;
          return `<div class="item-row dup-row">
            <input type="radio" name="dup-keep-${g.id}" class="radio" data-check="dup-keep" data-group="${g.id}" data-idx="${idx}" ${isKeep ? "checked" : ""} ${isProt ? "disabled" : ""} aria-label="保留 ${M.esc(c.path)}" />
            <span class="dup-role">${isKeep ? `<span class="tag live">${UI.ic("check")}保留这份</span>` : isProt ? `<span class="tag bad">受保护</span>` : `<span class="tag warn">可清理候选</span>`}</span>
            ${isKeep || isProt ? `<span class="row-lock">${UI.ic(isProt ? "lock" : "check")}</span>` : UI.cb(`data-check="dup-sel" data-id="${M.esc(c.id)}"`, !!st.sel.dupSel[c.id], false, "选择副本 " + c.path)}
            <div class="grow" style="min-width:0"><div class="path mono" style="font-size:12px;overflow-wrap:anywhere">${M.esc(c.path)}</div><div class="reason">修改时间 ${M.esc(c.time)}${c.note ? " · " + M.esc(c.note) : ""}</div></div>
            <div class="amt">${M.fmt(g.size)}</div>
          </div>`;
        }).join("")}
      </div>`;
    }).join("");
    const anyRemovable = st.data.dupGroups.some((g) => M.dupRemovable(g).length > 0);
    return `<div class="view-main"><div class="view-scroll" data-scroll="dup">
      <div class="page-head"><div><h1>重复文件</h1><p>分阶段识别（大小 → 文件身份 → 首尾采样 → 完整摘要 → 执行前复核）。每组至少保留一份；硬链接不是重复文件；受保护文件不参与删除。</p></div>
        <div class="actions">${anyRemovable ? `<button class="btn btn-sm" data-action="dup-select-all">全选可删副本</button><button class="btn btn-sm" data-action="dup-clear">取消选择</button>` : ""}</div></div>
      <div class="subtabs">${navSeg}<span class="spacer" style="flex:1"></span><span class="muted" style="font-size:12px">估算可释放约 ${M.fmt(M.sum(st.data.dupGroups.filter((g) => !g.hardlink), (g) => M.sum(M.dupRemovable(g), () => g.size)))}（实际可能更少）</span></div>
      <div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("info", "info", "默认不选任何副本。每组必须保留一份；不能通过全选删除全部副本。APFS 克隆/硬链接共享空间无法精确识别，实际释放可能小于估算；执行前会再次校验文件身份与内容摘要。")}</div>
      <div class="section" style="padding-top:0">${groupsHtml || UI.empty("没有发现重复文件", "扫描范围内没有内容相同的文件。")}</div>
      <div class="section list-footnote"><span class="muted">数据为示意。被保留的唯一副本在清理后仍会保留；被移入隔离区的副本可在隔离区恢复。</span></div>
    </div>
    ${selCount > 0 ? `<div class="action-bar"><span class="summary">已选 <b>${selCount}</b> 份副本 · 预计移入隔离区 <b>${M.fmt(stats.bytes)}</b>（尚未释放；每组仍保留一份）<span class="muted">· 实际释放可能更少</span></span><span class="spacer"></span><button class="btn-primary" data-action="dup-open-plan">移入隔离区…</button></div>` : ""}
    </div>`;
  };

  // ═══════════════════════ 历史 ═══════════════════════
  VIEWS.HistoryView = function () {
    const st = M.state;
    const list = st.data.history;
    const rows = list.map((h) => `<tr tabindex="0" role="button" data-action="history-open" data-id="${h.id}" class="${st.ui.historySel === h.id ? "selected" : ""}">
      <td class="secondary">${M.esc(h.time)}</td><td class="fw5">${M.esc(h.kind)}</td><td class="right">${h.items}</td>
      <td class="right fw6">${h.freed ? M.fmt(h.freed) : "0 B"}</td>
      <td class="right secondary">${h.quarantined ? M.fmt(h.quarantined) : "—"}</td>
      <td><span class="tag ${h.statusTone}">${M.esc(h.status)}</span></td>
      <td><button class="btn btn-sm" data-action="history-open" data-id="${h.id}">查看</button></td>
    </tr>`).join("");
    const main = `<div class="view-main"><div class="view-scroll" data-scroll="history">
      <div class="page-head"><div><h1>清理历史</h1><p>记录每次清理的规则版本、逐项结果、实际释放与隔离区占用；不记录文件内容，不上传。</p></div><div class="actions">${UI.tag("保留最近 100 条", "outline", "history")}</div></div>
      <div class="table-wrap" style="border-top:1px solid var(--border)"><table class="tbl">
        <colgroup><col style="width:18%"/><col style="width:26%"/><col style="width:7%"/><col style="width:13%"/><col style="width:13%"/><col style="width:11%"/><col style="width:12%"/></colgroup>
        <thead><tr><th>时间</th><th>类型</th><th class="right">项数</th><th class="right">实际释放</th><th class="right">隔离区占用</th><th>状态</th><th>操作</th></tr></thead>
        <tbody>${rows || `<tr class="no-hover"><td colspan="7">${UI.empty("还没有清理记录", "完成一次清理后，记录会保存在这里。")}</td></tr>`}</tbody>
      </table></div>
      <div class="section list-footnote"><span class="muted">实际释放只包含已删除文件；移入隔离区的空间不计入已释放，清空隔离区后才计入。</span></div>
    </div></div>`;
    return { main, inspector: st.ui.historySel ? HistoryInspector() : "" };
  };
  function HistoryInspector() {
    const st = M.state, h = st.data.history.find((x) => x.id === st.ui.historySel);
    if (!h) return "";
    const outs = (h.outcomes || []).map((o) => {
      if (o.item) return { name: o.item.name, state: o.state, note: o.reason, size: o.item.size, freed: o.freed, quar: o.quarantined };
      return { name: o.name, state: o.state, note: o.note, size: o.size, freed: o.freed, quar: o.quarantined || 0 };
    });
    return `<aside class="inspector" aria-label="清理记录详情">
      <div class="inspector-head"><div class="grow"><h2>${M.esc(h.kind)}</h2><div class="sub">${M.esc(h.time)} · 状态：${M.esc(h.status)}</div></div><button class="btn-ghost btn btn-sm" data-action="close-inspector" aria-label="关闭">${UI.ic("x")}</button></div>
      <div class="inspector-body">
        <div class="insp-section">${UI.kv([["实际释放", h.freed ? `<b>${M.fmt(h.freed)}</b>` : "0 B"], ["隔离区占用", h.quarantined ? `${M.fmt(h.quarantined)}（未释放）` : "0 B"], ["涉及项数", String(h.items)], ["跳过 / 失败", `${h.skippedCount || 0} / ${h.failedCount || 0}`], ["规则集版本", "r0.1-2026.12"]])}<p class="secondary" style="font-size:12px;margin:8px 0 0">${M.esc(h.detail)}</p></div>
        ${outs.length ? `<div class="insp-section"><h3>逐项结果</h3>${outs.map((o) => `<div class="assoc-row"><div class="grow"><div class="a-name">${M.esc(o.name)}</div><div class="a-path">${M.esc(o.note || "")}</div></div><div class="a-side"><span class="tag ${o.state === "成功" ? "live" : o.state === "跳过" ? "wait" : o.state === "失败" ? "bad" : "warn"}">${M.esc(o.state)}</span><span class="sub muted">${o.quar ? "隔离 " + M.fmt(o.quar) : o.freed ? "释放 " + M.fmt(o.freed) : M.fmt(o.size)}</span></div></div>`).join("")}</div>` : ""}
        <div class="insp-section"><div class="row wrap" style="gap:6px">${h.scope === "restore" ? "" : `<button class="btn btn-sm" data-go="/quarantine">${UI.ic("lock")}打开隔离区</button>`}<button class="btn btn-sm" data-action="close-inspector">关闭</button></div></div>
      </div>
    </aside>`;
  }

  // ═══════════════════════ 隔离区 ═══════════════════════
  VIEWS.QuarantineView = function () {
    const st = M.state, qs = M.quarantineStats();
    const list = st.data.quarantine;
    const rows = list.map((q) => `<tr class="no-hover">
      <td><div class="fw5">${M.esc(q.name)}</div><div class="sub">${M.esc(q.kind)} · ${q.conflict ? `<span class="tag warn">恢复冲突</span>` : `<span class="tag live">可恢复</span>`}</div></td>
      <td class="mono secondary" style="font-size:11px;overflow-wrap:anywhere">${M.esc(q.orig)}${q.conflict ? `<div class="sub" style="color:var(--warning)">${M.esc(q.conflictNote || "")}</div>` : ""}</td>
      <td class="right fw5">${M.fmt(q.size)}</td>
      <td class="secondary">${M.esc(q.time)}</td>
      <td class="nowrap"><button class="btn btn-sm" data-action="q-restore" data-id="${q.id}">${UI.ic("refresh")}恢复</button> <button class="btn-danger btn btn-sm" data-action="q-purge" data-id="${q.id}">彻底删除</button></td>
    </tr>`).join("");
    return `<div class="view-main"><div class="view-scroll" data-scroll="quarantine">
      <div class="page-head">
        <div><h1>隔离区</h1><p>隔离区中的数据仍占用磁盘空间，彻底删除后才会释放。每项都有原始路径与身份记录，可恢复；原路径被占用时不会覆盖。</p></div>
        <div class="actions">${UI.tag(qs.count ? `占用 ${M.fmt(qs.bytes)} · 尚未释放` : "隔离区为空", qs.count ? "warn" : "neutral", "info")}<button class="btn-danger btn" data-action="q-clear-all" ${qs.count === 0 ? "disabled" : ""}>${UI.ic("trash")}清空隔离区…</button></div>
      </div>
      <div class="section" style="padding-top:0;padding-bottom:8px">${UI.notice("warn", "alert", "<b>移入隔离区不会释放空间</b>：同一磁盘内的重命名仍占用原容量。清空隔离区（彻底删除）后才真正释放。自动清除默认关闭（永不自动删除），可在设置中修改。")}</div>
      ${list.length ? `<div class="table-wrap" style="border-top:1px solid var(--border)"><table class="tbl">
        <colgroup><col style="width:22%"/><col style="width:36%"/><col style="width:10%"/><col style="width:13%"/><col style="width:19%"/></colgroup>
        <thead><tr><th>项目</th><th>原始路径</th><th class="right">大小</th><th>移入时间</th><th>操作</th></tr></thead>
        <tbody>${rows}</tbody>
      </table></div>` : UI.empty("隔离区为空", "应用卸载、大文件、重复文件或需要恢复的清理项会放入这里。")}
      <div class="section list-footnote"><span class="muted">恢复前会校验原路径不存在、文件身份未变；有冲突时不覆盖现有文件。清空隔离区会永久删除其中所有条目。</span></div>
    </div></div>`;
  };

  // ═══════════════════════ 设置 ═══════════════════════
  VIEWS.SettingsView = function () {
    const st = M.state, ui = st.ui, r1 = st.protoMode === "r1";
    const tabs = [["protection", "保护规则"], ["scope", "扫描范围"], ["quarantine", "隔离区"], ["permissions", "权限"]].filter(([k]) => !(r1 && k === "quarantine"));
    const tabBar = `<div class="settings-nav">${tabs.map(([k, l]) => `<button type="button" class="${ui.settingsTab === k ? "on" : ""}" data-action="settings-tab" data-id="${k}">${M.esc(l)}</button>`).join("")}</div>`;
    let pane = "";
    if (ui.settingsTab === "protection") {
      const builtin = st.data.protections.filter((p) => p.builtin);
      const user = st.data.protections.filter((p) => !p.builtin);
      pane = `
        <div class="set-row"><div class="grow"><div class="t">永久保护规则（内置，不可关闭）</div><div class="d">保护规则优先级高于清理规则、批量选择与用户勾选；不能通过勾选或隔离区绕过。</div></div>${UI.tag("优先于一切", "live", "shield")}</div>
        <div class="panel" style="margin-bottom:10px">${builtin.map((p) => `<div class="panel-row"><span class="tag neutral">${UI.ic("lock")}内置</span><div class="grow"><div class="fw5">${M.esc(p.kind)} · ${M.esc(p.value)}</div><div class="sub muted">${M.esc(p.note)}</div></div></div>`).join("")}</div>
        <div class="set-row"><div class="grow"><div class="t">用户添加的保护项</div><div class="d">只能增加保护，不能解除内置保护</div></div></div>
        <div class="panel" style="margin-bottom:10px">${user.length ? user.map((p) => `<div class="panel-row"><span class="tag outline">${M.esc(p.kind)}</span><div class="grow"><div class="fw5 mono" style="font-size:12px">${M.esc(p.value)}</div><div class="sub muted">${M.esc(p.note || "")}</div></div><button class="btn btn-sm" data-action="prot-remove" data-id="${p.id}">移除</button></div>`).join("") : `<div class="empty" style="padding:14px">暂无用户保护项</div>`}</div>
        <div class="set-row" style="align-items:flex-end;gap:8px"><div class="grow"><div class="t">添加保护</div><div class="d">支持路径或文件名模式（例如 **/.env 或 ~/work/client-secret-project）</div>
          <div class="row wrap" style="margin-top:6px;gap:6px">${UI.select("prot-kind", "路径", [["路径", "路径"], ["模式", "模式"]], 'aria-label="保护类型"')}<input id="prot-value" class="input" style="flex:1;min-width:180px" placeholder="~/work/my-project 或 **/*.key" aria-label="保护路径或模式" /><input id="prot-note" class="input" style="width:120px" placeholder="备注（可选）" aria-label="保护备注" /><button class="btn btn-sm" data-action="prot-add">+ 添加保护</button></div>
        </div></div>
        <div class="set-row"><div class="grow"><div class="t">保护示例</div><div class="d"><span class="mono">.env</span>、<span class="mono">*.pem</span>、SSH Key、credentials 文件、用户自定义永久保护文件与无法确认是否重要的 ignored 文件：即使 Worktree 已合并，也会阻止移除，且不会被移动/复制/删除。</div></div>${UI.tag(".env 永久保护", "warn", "shield")}</div>`;
    } else if (ui.settingsTab === "scope") {
      const roots = st.settings.devRoots;
      const presets = st.data.devRootPresets.filter((r) => !roots.includes(r));
      const excl = st.settings.excludedPaths || [];
      pane = `
        <div class="set-row"><div class="grow"><div class="t">开发根目录</div><div class="d">只扫描这里列出的目录；不会默认递归整个个人目录。${r1 ? "R1 扫描范围对应开发清理。" : ""}</div></div></div>
        <div class="chips" style="margin-bottom:10px">${roots.map((r) => `<span class="chip"><span class="mono">${M.esc(r)}</span><button type="button" data-action="settings-remove-root" data-id="${M.esc(r)}" aria-label="移除 ${M.esc(r)}">${UI.ic("x")}</button></span>`).join("") || `<span class="muted">未配置</span>`}</div>
        <div class="row wrap" style="gap:6px;margin-bottom:10px">${presets.length ? `${UI.select("root-preset", presets[0], presets.map((r) => [r, r]), 'aria-label="选择要添加的开发目录"')}<button class="btn btn-sm" data-action="settings-add-root">+ 添加开发目录</button>` : `<span class="muted" style="font-size:12px">所有预设开发目录已添加</span>`}</div>
        <div class="set-row"><div class="grow"><div class="t">排除的目录</div><div class="d">排除路径下的项目不会被发现或扫描</div></div><input id="excl-input" class="input" placeholder="例如 ~/work/legacy-admin" aria-label="要排除的路径" /><button class="btn btn-sm" data-action="settings-add-excl">+ 排除</button></div>
        ${excl.length ? `<div class="chips" style="margin-bottom:10px">${excl.map((e) => `<span class="chip"><span class="mono">${M.esc(e)}</span><button type="button" data-action="settings-remove-excl" data-id="${M.esc(e)}" aria-label="取消排除 ${M.esc(e)}">${UI.ic("x")}</button></span>`).join("")}</div>` : ""}
        ${UI.kv([
          ["Rust 增量保留期", `<input id="set-keep-days" class="input" type="number" min="1" max="30" value="${st.settings.keepDays}" data-change="set-keep-days" style="width:70px" aria-label="Rust 增量保留天数" /> 天（超过才视为可清理）`],
          ["扫描隐藏文件", `<span class="tag live">包含</span>（缓存与构建目录多为隐藏目录）`],
          ["并发扫描根目录", `${UI.select("set-concurrency", String(st.settings.scanConcurrency), [["1", "1"], ["2", "2（默认）"], ["4", "4"]], 'data-change="set-concurrency" aria-label="并发扫描根目录数量"')}`],
        ])}
        <div class="notice info" style="margin-top:10px">${UI.ic("info")}<div class="grow">R1 只会扫描用户配置的开发根目录；系统临时文件与日志清理在后续阶段（R4）提供，不作为 R1 范围。</div></div>`;
    } else if (ui.settingsTab === "quarantine") {
      const qs = M.quarantineStats();
      pane = `
        <div class="set-row"><div class="grow"><div class="t">当前隔离区占用</div><div class="d">${qs.count} 项 · 尚未释放空间（清空隔离区后才释放）</div></div>${UI.tag(M.fmt(qs.bytes), "warn", "info")}<button class="btn btn-sm" data-go="/quarantine">查看</button></div>
        <div class="set-row"><div class="grow"><div class="t">自动彻底清除隔离区</div><div class="d">默认关闭（永不自动删除）；开启后会在到期 24 小时前发送系统通知</div></div>${UI.seg([["never", "永不"], ["7", "7 天"], ["14", "14 天"], ["30", "30 天"]], st.settings.autoPurgeDays === 0 ? "never" : String(st.settings.autoPurgeDays), "set-autopurge")}</div>
        <div class="set-row"><div class="grow"><div class="t">跨卷 / 外置卷</div><div class="d">第一版不对跨卷项目执行隔离移动；外置卷仅分析。</div></div>${UI.tag("保守模式", "outline")}</div>
        <div class="set-row"><div class="grow"><div class="t">隔离区位置</div><div class="d mono" style="font-size:11px">~/Library/Application Support/com.mengmian.agentgate/cleanup/quarantine/</div></div></div>`;
    } else {
      pane = `
        <div class="set-row"><div class="grow"><div class="t">完全磁盘访问权限（Full Disk Access）</div><div class="d">未授权。MuxLayer 默认不申请；受系统隐私保护的目录（Safari/Mail/Messages 等）会被跳过并如实标注为「无法访问」，不计入容量。</div></div>${UI.tag("未授权 · 不强制", "warn")}<button class="btn btn-sm" data-action="open-permissions">查看说明</button></div>
        <div class="set-row"><div class="grow"><div class="t">管理员权限 / 特权 Helper</div><div class="d">清理中心不使用 root，不安装常驻特权服务，不要求关闭系统保护机制；需要管理员权限的项目会明确标记并跳过。</div></div>${UI.tag("永不提权", "live", "shield")}</div>
        <div class="set-row"><div class="grow"><div class="t">后台常驻</div><div class="d">没有 daemon / helper / 常驻监听；离开清理页面即取消任务并释放资源。</div></div>${UI.tag("无", "live")}</div>`;
    }
    return `<div class="view-main"><div class="view-scroll" data-scroll="settings">
      <div class="page-head"><div><h1>设置与保护规则</h1><p>保护规则只能扩大保护，不能扩大清理范围；所有限制都是内置默认值，用户无法把系统路径加入清理范围。</p></div></div>
      <div class="section" style="padding-top:0"><div class="settings-grid">${tabBar}<div class="settings-pane">${pane}</div></div></div>
      <div class="section">
        <div class="proto-panel">
          <div class="row wrap" style="gap:8px"><span class="tag outline">${UI.ic("settings")}原型预览控制</span><span class="muted" style="font-size:12px">仅用于原型评审，不属于正式产品功能，不会出现在正式产品中</span></div>
          <div class="row wrap" style="gap:10px;margin-top:8px">
            <label class="proto-inline">数据规模 ${UI.select("data-scale", st.dataScale, [["default", "默认示意数据"], ["100", "100 个项目"], ["500", "500 个项目"], ["300", "300 个应用"], ["100wt", "100 个 Worktree"]], 'data-change="data-scale" aria-label="原型数据规模"')}</label>
            <label class="proto-inline">原型视图 <span class="tag outline">右上角也可切换</span></label>
            <button class="btn btn-sm" data-action="reset-demo">${UI.ic("refresh")}重置演示数据</button>
          </div>
          <div class="sub muted" style="margin-top:6px">重置会恢复到初始示意状态，方便反复验收；所有数据仅存在于当前页面内存中，刷新页面即恢复初始状态。</div>
        </div>
      </div>
    </div></div>`;
  };

  // ═══════════════════════ 结果页 ═══════════════════════
  VIEWS.ResultView = function () {
    const st = M.state, r = st.result;
    if (!r) return `<div class="view-main"><div class="view-scroll"><div class="section" style="padding-top:20px">${UI.empty("没有可查看的清理结果", "完成一次清理后，会在这里显示逐项结果。", `<button class="btn" data-go="${st.protoMode === "r1" ? "/dev" : "/smart"}">返回</button>`)}</div></div></div>`;
    const t = r.totals, partial = r.status === "PartiallyCompleted";
    const outs = r.outcomes.map((o) => {
      const tone = o.state === "成功" ? "live" : o.state === "跳过" ? "wait" : o.state === "失败" ? "bad" : "warn";
      return `<div class="item-row"><span class="tag ${tone}">${M.esc(o.state)}</span><div class="grow" style="min-width:0"><div class="fw5">${M.esc(o.item.name)}</div><div class="reason">${M.esc(o.reason)}</div><div class="path mono">${M.esc(o.item.path || "")}</div></div><div class="amt">${o.state === "成功" && o.quarantined ? `隔离 ${M.fmt(o.quarantined)}` : o.state === "成功" && o.freed ? `释放 ${M.fmt(o.freed)}` : M.fmt(o.item.size)}</div></div>`;
    }).join("");
    const back = r.backRoute || (st.protoMode === "r1" ? "/dev" : "/smart");
    return `<div class="view-main"><div class="view-scroll" data-scroll="result">
      <div class="result-hero ${partial ? "fail" : ""}">
        <div class="row wrap" style="gap:8px"><span class="tag ${partial ? "warn" : "live"}">${UI.ic(partial ? "alert" : "check")}${partial ? "部分完成" : "完成"}</span><span class="muted" style="font-size:12px">${M.esc(r.finishedAt)} · 规则集 r0.1</span></div>
        <h1 style="margin-top:8px;font-size:20px">${M.esc(r.title)}${partial ? "：部分完成" : "完成"}</h1>
        ${partial ? `<div class="section" style="padding:8px 0 0">${UI.notice("warn", "alert", `本次有 <b>${t.skippedCount}</b> 项被跳过、<b>${t.failedCount}</b> 项失败；未完成的对象保持原样，不会被删除。已成功完成的项不会回滚（直接删除不可恢复，隔离项仍可在隔离区恢复）。`)}</div>` : ""}
        <div class="result-metrics">
          <div><div class="n">${t.processed} / ${t.total}</div><div class="l">已处理对象</div></div>
          <div><div class="n">${t.deletedCount}</div><div class="l">已删除对象（直接释放）</div></div>
          <div><div class="n">${t.quarantinedCount}</div><div class="l">已隔离对象（未释放）</div></div>
          <div><div class="n">${M.fmt(t.freed)}</div><div class="l">已删除文件的已知占用（预计释放）</div></div>
          <div><div class="n">${t.freed > 0 ? M.fmtSigned(t.observedDiskDelta) : "0 B"}</div><div class="l">观察到的磁盘可用空间变化</div></div>
          <div><div class="n">${M.fmt(t.quarantined)}</div><div class="l">未释放的隔离空间</div></div>
          <div><div class="n ${t.skippedCount ? "warn" : ""}">${t.skippedCount}</div><div class="l">跳过项${t.skippedBytes ? `（${M.fmt(t.skippedBytes)}）` : ""}</div></div>
          <div><div class="n ${t.failedCount ? "err" : ""}">${t.failedCount}</div><div class="l">失败项${t.failedBytes ? `（${M.fmt(t.failedBytes)}）` : ""}</div></div>
        </div>
        <div class="sub muted" style="margin-top:8px">卷可用空间变化可能受其他进程影响，仅作对照；隔离区与废纸篓不计入实际释放。${t.freed > 0 ? `已知占用与观察到变化的差异 ${M.fmt(Math.abs(t.freed - t.observedDiskDelta))} 来自系统统计粒度与其他进程写入。` : ""}</div>
      </div>
      ${(r.notes || []).length ? `<div class="section" style="padding-top:6px">${UI.notice("info", "info", r.notes.map((n) => M.esc(n)).join("<br>"))}</div>` : ""}
      <div class="section">
        <div class="panel"><div class="panel-head">逐项结果 <span class="hint">成功 ${r.outcomes.filter((o) => o.state === "成功").length} · 跳过 ${t.skippedCount} · 失败 ${t.failedCount}</span></div>${outs}</div>
        <div class="row wrap" style="margin-top:10px;gap:8px">
          <button class="btn-primary" data-action="result-finish" data-back="${back}">完成，返回</button>
          <button class="btn" data-action="result-history" data-id="${r.historyId || ""}">${UI.ic("history")}查看历史</button>
          ${st.protoMode === "full" ? `<button class="btn" data-go="/quarantine">${UI.ic("lock")}隔离区</button>` : ""}
        </div>
      </div>
    </div></div>`;
  };
})();