/* 原型共享 UI 辅助（仅静态展示用） */
(function () {
  "use strict";
  const M = window.M;
  const UI = {
    ic(name, cls) { return `<svg class="${cls || ""}" aria-hidden="true"><use href="#i-${name}"/></svg>`; },
    tag(text, tone, icon) { return `<span class="tag ${tone || ""}">${icon ? UI.ic(icon) : ""}${M.esc(text)}</span>`; },
    tech(summary, html) { return `<details class="tech-details"><summary>${M.esc(summary || "技术详情")}</summary><div class="tech-body">${html}</div></details>`; },
    cb(attrs, checked, disabled, label) {
      return `<input type="checkbox" class="cb" ${attrs} ${checked ? "checked" : ""} ${disabled ? "disabled" : ""} aria-label="${M.esc(label || "")}" />`;
    },
    indent(level) { return "  ".repeat(level || 0); },
    notice(tone, icon, html, actions) {
      return `<div class="notice ${tone || ""}" role="${tone === "bad" ? "alert" : "status"}">${icon ? UI.ic(icon) : ""}<div class="grow">${html}</div>${actions ? `<div class="notice-actions">${actions}</div>` : ""}</div>`;
    },
    empty(title, desc, actions) {
      return `<div class="empty"><h3>${M.esc(title)}</h3><div>${M.esc(desc || "")}</div>${actions ? `<div class="empty-actions">${actions}</div>` : ""}</div>`;
    },
    kv(rows) {
      return `<div class="kv">${rows.map(([k, v]) => `<div class="k">${M.esc(k)}</div><div class="v">${v}</div>`).join("")}</div>`;
    },
    iconTile(icon, cls) { return `<span class="icon-tile ${cls || ""}">${M.esc(icon)}</span>`; },
    seg(items, active, action, extra) {
      return `<div class="segmented" role="group">${items.map(([k, label]) => `<button type="button" class="${k === active ? "on" : ""}" data-action="${action}" data-id="${M.esc(k)}" aria-pressed="${k === active}" ${extra || ""}>${M.esc(label)}</button>`).join("")}</div>`;
    },
    bar(ratio, cls) { return `<span class="mini-bar ${cls || "c2"}" style="width:${Math.max(2, Math.min(100, ratio))}%"></span>`; },
    select(id, value, options, attrs) {
      return `<select id="${id}" class="select" ${attrs || ""}>${options.map(([v, l]) => `<option value="${M.esc(v)}" ${v === value ? "selected" : ""}>${M.esc(l)}</option>`).join("")}</select>`;
    },
    checkboxIndet(el, state) { el.indeterminate = state === "indeterminate"; },
  };
  window.UI = UI;
})();