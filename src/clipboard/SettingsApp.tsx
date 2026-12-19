import { useCallback, useEffect, useState } from "react";
import { Switch } from "@/components/ui";
import { applyStoredTheme } from "@/lib/theme";
import type { ClipboardSettings } from "@/lib/bindings";
import {
  applyClipboardSettings,
  fetchClipboardSettings,
  fetchStorageStats,
} from "./api";
import "./clipboard.css";

type Section = "general" | "keys" | "rules" | "storage";

export function SettingsApp() {
  const [section, setSection] = useState<Section>("general");
  const [settings, setSettings] = useState<ClipboardSettings | null>(null);
  const [statsLine, setStatsLine] = useState("");

  const load = useCallback(async () => {
    const s = await fetchClipboardSettings();
    setSettings(s);
    try {
      const stats = await fetchStorageStats();
      setStatsLine(
        `共 ${stats.entry_count} 条，收藏 ${stats.favorite_count}，计入限额 ${formatBytes(stats.billed_bytes)}，磁盘约 ${formatBytes(stats.disk_bytes)}`,
      );
    } catch {
      setStatsLine("历史库尚未启用");
    }
  }, []);

  useEffect(() => {
    applyStoredTheme();
    void load();
  }, [load]);

  const patch = async (partial: Parameters<typeof applyClipboardSettings>[0]) => {
    if (!settings) return;
    const next = await applyClipboardSettings({
      ...partial,
      expected_revision: settings.revision,
    });
    setSettings(next);
    await load();
  };

  if (!settings) {
    return <p className="p-6 text-sm">加载设置…</p>;
  }

  return (
    <div className="clipboard-settings">
      <nav className="clipboard-settings-nav" aria-label="设置分区">
        <NavBtn active={section === "general"} onClick={() => setSection("general")}>
          通用
        </NavBtn>
        <NavBtn active={section === "keys"} onClick={() => setSection("keys")}>
          键盘快捷键
        </NavBtn>
        <NavBtn active={section === "rules"} onClick={() => setSection("rules")}>
          规则
        </NavBtn>
        <NavBtn active={section === "storage"} onClick={() => setSection("storage")}>
          存储与清理
        </NavBtn>
      </nav>
      <main className="clipboard-settings-main">
        {section === "general" ? (
          <>
            <h1 className="mb-4 text-xl font-medium">通用</h1>
            <div className="rounded-xl border border-border bg-card p-4">
              <Row
                title="记录剪贴板历史"
                hint="开启后在本地保存复制内容；关闭后不清空已有记录。"
              >
                <Switch
                  checked={settings.recording_enabled}
                  onChange={(v) => void patch({ recording_enabled: v })}
                  label="记录剪贴板历史"
                />
              </Row>
              <Row title="记录图片">
                <Switch
                  checked={settings.record_images}
                  onChange={(v) => void patch({ record_images: v })}
                  label="记录图片"
                />
              </Row>
              <Row title="记录文件路径">
                <Switch
                  checked={settings.record_file_paths}
                  onChange={(v) => void patch({ record_file_paths: v })}
                  label="记录文件路径"
                />
              </Row>
              <Row title="自动去重">
                <Switch
                  checked={settings.dedupe_enabled}
                  onChange={(v) => void patch({ dedupe_enabled: v })}
                  label="自动去重"
                />
              </Row>
            </div>
            <h2 className="mb-2 mt-6 text-base font-medium">面板与粘贴</h2>
            <div className="rounded-xl border border-border bg-card p-4">
              <Row title="面板排数">
                <select
                  className="rounded-md border border-border bg-card-secondary px-2 py-1 text-sm"
                  value={settings.panel_rows}
                  onChange={(e) => void patch({ panel_rows: Number(e.target.value) })}
                >
                  {[1, 2, 3, 4].map((n) => (
                    <option key={n} value={n}>
                      {n} 排
                    </option>
                  ))}
                </select>
              </Row>
              <Row title="粘贴后收起">
                <Switch
                  checked={settings.collapse_after_paste}
                  onChange={(v) => void patch({ collapse_after_paste: v })}
                  label="粘贴后收起"
                />
              </Row>
            </div>
          </>
        ) : null}
        {section === "keys" ? (
          <>
            <h1 className="mb-4 text-xl font-medium">键盘快捷键</h1>
            <p className="text-sm text-text-secondary">
              唤起：{settings.invoke_shortcut}（可在后续版本录制修改）
            </p>
          </>
        ) : null}
        {section === "rules" ? (
          <>
            <h1 className="mb-4 text-xl font-medium">规则</h1>
            <Row title="忽略瞬时内容">
              <Switch
                checked={settings.ignore_transient}
                onChange={(v) => void patch({ ignore_transient: v })}
                label="忽略瞬时内容"
              />
            </Row>
            <Row title="忽略机密标记">
              <Switch
                checked={settings.ignore_concealed}
                onChange={(v) => void patch({ ignore_concealed: v })}
                label="忽略机密标记"
              />
            </Row>
          </>
        ) : null}
        {section === "storage" ? (
          <>
            <h1 className="mb-4 text-xl font-medium">存储与清理</h1>
            <p className="mb-4 text-sm text-text-secondary">{statsLine}</p>
            <Row title="数量上限">
              <input
                type="number"
                min={50}
                className="w-24 rounded-md border border-border px-2 py-1 text-sm"
                value={settings.max_entries}
                onChange={(e) => void patch({ max_entries: Number(e.target.value) })}
              />
            </Row>
            <Row title="容量上限 (MiB)">
              <input
                type="number"
                min={10}
                className="w-24 rounded-md border border-border px-2 py-1 text-sm"
                value={settings.max_bytes_mb}
                onChange={(e) => void patch({ max_bytes_mb: Number(e.target.value) })}
              />
            </Row>
            <Row title="保留天数">
              <input
                type="number"
                min={1}
                className="w-24 rounded-md border border-border px-2 py-1 text-sm"
                value={settings.retention_days}
                onChange={(e) => void patch({ retention_days: Number(e.target.value) })}
              />
            </Row>
          </>
        ) : null}
      </main>
    </div>
  );
}

function NavBtn({
  children,
  active,
  onClick,
}: {
  children: React.ReactNode;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button type="button" data-active={active} onClick={onClick}>
      {children}
    </button>
  );
}

function Row({
  title,
  hint,
  children,
}: {
  title: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="clipboard-setting-row">
      <div>
        <div>{title}</div>
        {hint ? <div className="text-xs text-text-muted">{hint}</div> : null}
      </div>
      {children}
    </div>
  );
}

function formatBytes(n: number) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
}