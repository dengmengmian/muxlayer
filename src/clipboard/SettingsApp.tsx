import { useCallback, useEffect, useState } from "react";
import { AppWindow, Minus, Plus } from "lucide-react";
import {
  ShortcutDialog,
  shortcutLabel,
} from "@/components/common/ShortcutDialog";
import { I18nProvider, useI18n } from "@/lib/i18n";
import { events } from "@/lib/bindings";
import { formatInvokeError } from "./errors";
import { Switch } from "@/components/ui";
import { applyStoredTheme } from "@/lib/theme";
import type {
  ClipboardSettings,
  CleanupScope,
  CleanupPreview,
} from "@/lib/bindings";
import {
  applyClipboardSettings,
  confirmClipboardCleanup,
  fetchClipboardSettings,
  fetchIgnoredAppIcons,
  fetchStorageStats,
  previewClipboardCleanup,
  pickIgnoredApplication,
  resetClipboardHistory,
} from "./api";
import { CardSizeSettings } from "./CardSizeSettings";
import "./clipboard.css";

type Section = "general" | "keys" | "rules" | "storage";

export function SettingsApp() {
  const [section, setSection] = useState<Section>("general");
  const [settings, setSettings] = useState<ClipboardSettings | null>(null);
  const [error, setError] = useState("");
  const [statsLine, setStatsLine] = useState("");

  const load = useCallback(async () => {
    const s = await fetchClipboardSettings();
    setSettings(s);
    try {
      const stats = await fetchStorageStats();
      setStatsLine(
        `当前版本共 ${stats.entry_count} 条，收藏 ${stats.favorite_count}，计入限额 ${formatBytes(stats.billed_bytes)}，磁盘约 ${formatBytes(stats.disk_bytes)}`
      );
    } catch (e) {
      setStatsLine(
        s.recording_enabled
          ? `无法读取存储统计：${formatInvokeError(e)}`
          : "历史库尚未启用"
      );
    }
  }, []);

  useEffect(() => {
    applyStoredTheme();
    const refresh = () =>
      void load().catch((e) => setError(formatInvokeError(e)));
    refresh();
    const listener = events.clipboardPreferencesChanged.listen(refresh);
    return () => {
      void listener.then((unlisten) => unlisten());
    };
  }, [load]);

  const patch = async (
    partial: Parameters<typeof applyClipboardSettings>[0],
    report: (message: string) => void = setError
  ) => {
    if (!settings) return;
    setError("");
    try {
      const next = await applyClipboardSettings({
        ...partial,
        expected_revision: settings.revision,
      });
      if (next) setSettings(next);
      await load();
      return true;
    } catch (e) {
      report(formatInvokeError(e));
      await load().catch((err) => setError(formatInvokeError(err)));
    }
  };

  if (!settings) {
    return <p className="p-6 text-sm">{error || "加载设置…"}</p>;
  }

  return (
    <div className="clipboard-settings">
      <nav className="clipboard-settings-nav" aria-label="设置分区">
        <NavBtn
          active={section === "general"}
          onClick={() => setSection("general")}
        >
          通用
        </NavBtn>
        <NavBtn active={section === "keys"} onClick={() => setSection("keys")}>
          键盘快捷键
        </NavBtn>
        <NavBtn
          active={section === "rules"}
          onClick={() => setSection("rules")}
        >
          规则
        </NavBtn>
        <NavBtn
          active={section === "storage"}
          onClick={() => setSection("storage")}
        >
          存储与清理
        </NavBtn>
      </nav>
      <main key={section} className="clipboard-settings-main">
        {error && (
          <p role="alert" className="mb-3 text-sm text-error">
            {error}
          </p>
        )}
        {section === "general" ? (
          <>
            <h1 className="mb-4 text-xl font-medium">通用</h1>
            <CardSizeSettings
              settings={settings}
              patch={async (change) => {
                await patch(change);
              }}
            />
            <h2 className="mb-2 mt-6 text-base font-medium">记录</h2>
            <div className="rounded-xl border border-border bg-card p-4">
              <Row
                title="记录剪贴板历史"
                hint="复制内容会在本地以明文保存，可能包含密码等敏感信息。关闭后不清空已有记录。"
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
              <Row title="粘贴后收起">
                <Switch
                  checked={settings.collapse_after_paste}
                  onChange={(v) => void patch({ collapse_after_paste: v })}
                  label="粘贴后收起"
                />
              </Row>
              {(
                [
                  ["pin_after_use", "使用后移到最前"],
                  ["remember_last_group", "记住上次分组"],
                  ["plain_text_default", "默认粘贴纯文本"],
                  ["show_source", "显示来源应用"],
                ] as const
              ).map(([key, title]) => (
                <Row key={key} title={title}>
                  <Switch
                    checked={settings[key]}
                    onChange={(v) => void patch({ [key]: v })}
                    label={title}
                  />
                </Row>
              ))}
            </div>
          </>
        ) : null}
        {section === "keys" ? (
          <>
            <h1 className="mb-4 text-xl font-medium">键盘快捷键</h1>
            <I18nProvider>
              <ShortcutEditor
                value={settings.invoke_shortcut}
                enabled={settings.recording_enabled}
                save={(value, takeover, report) =>
                  patch(
                    { invoke_shortcut: value, shortcut_takeover: takeover },
                    report
                  )
                }
              />
            </I18nProvider>
            <ShortcutTable />
          </>
        ) : null}
        {section === "rules" ? (
          <>
            <h1 className="mb-4 text-xl font-medium">规则</h1>
            <IgnoredApps
              apps={settings.ignored_apps}
              save={async (apps) => {
                await patch({ ignored_apps: apps });
              }}
            />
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
                key={settings.revision}
                defaultValue={settings.max_entries}
                onBlur={(e) => {
                  const el = e.currentTarget;
                  const n = el.valueAsNumber;
                  if (n === settings.max_entries) return;
                  if (
                    !el.checkValidity() ||
                    !Number.isSafeInteger(n) ||
                    (n < settings.max_entries &&
                      !window.confirm(
                        "降低上限可能清除部分未收藏记录，确定继续？"
                      ))
                  ) {
                    el.value = String(settings.max_entries);
                    return;
                  }
                  void patch({ max_entries: n });
                }}
              />
            </Row>
            <Row title="容量上限 (MiB)">
              <input
                type="number"
                min={10}
                className="w-24 rounded-md border border-border px-2 py-1 text-sm"
                key={settings.revision}
                defaultValue={settings.max_bytes_mb}
                onBlur={(e) => {
                  const el = e.currentTarget;
                  const n = el.valueAsNumber;
                  if (n === settings.max_bytes_mb) return;
                  if (
                    !el.checkValidity() ||
                    !Number.isSafeInteger(n) ||
                    (n < settings.max_bytes_mb &&
                      !window.confirm(
                        "降低上限可能清除部分未收藏记录，确定继续？"
                      ))
                  ) {
                    el.value = String(settings.max_bytes_mb);
                    return;
                  }
                  void patch({ max_bytes_mb: n });
                }}
              />
            </Row>
            <Row title="保留天数">
              <input
                type="number"
                min={1}
                className="w-24 rounded-md border border-border px-2 py-1 text-sm"
                key={settings.revision}
                defaultValue={settings.retention_days}
                onBlur={(e) => {
                  const el = e.currentTarget;
                  const n = el.valueAsNumber;
                  if (n === settings.retention_days) return;
                  if (
                    !el.checkValidity() ||
                    !Number.isSafeInteger(n) ||
                    (n < settings.retention_days &&
                      !window.confirm(
                        "降低上限可能清除部分未收藏记录，确定继续？"
                      ))
                  ) {
                    el.value = String(settings.retention_days);
                    return;
                  }
                  void patch({ retention_days: n });
                }}
              />
            </Row>
            <CleanupActions
              onDone={() =>
                void load().catch((e) => setError(formatInvokeError(e)))
              }
            />
            <Row
              title="重置历史库"
              hint="仅清空当前版本的历史库，旧版本的数据不受影响。"
            >
              <button
                type="button"
                className="clipboard-paste-btn"
                onClick={() => {
                  if (
                    !window.confirm(
                      "确定删除当前版本的所有历史记录、收藏和分组？此操作无法恢复。"
                    )
                  ) {
                    return;
                  }
                  setError("");
                  void resetClipboardHistory()
                    .catch((e) => setError(formatInvokeError(e)))
                    .then(load)
                    .catch((e) => setError(formatInvokeError(e)));
                }}
              >
                重置
              </button>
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

const windows = /Win/.test(navigator.platform);
function ShortcutEditor({
  value,
  enabled,
  save,
}: {
  value: string;
  enabled: boolean;
  save: (
    v: string,
    takeover: boolean,
    report?: (reason: string) => void
  ) => Promise<boolean | undefined>;
}) {
  const { t } = useI18n();
  const [active, setActive] = useState(false);
  const [busy, setBusy] = useState(false);
  const defaultKey = windows ? "Control+Alt+V" : "Control+Command+V";
  const platform = windows ? "windows" : "macos";
  const commit = async (
    key: string,
    takeover: boolean,
    report?: (reason: string) => void
  ) => {
    setBusy(true);
    try {
      if (await save(key, takeover, report)) setActive(false);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="clipboard-invoke-key">
      <div>
        <span>唤起或收起</span>
        <kbd>{shortcutLabel(value, platform, t("shot.space"))}</kbd>
      </div>
      <button
        className="clipboard-select"
        type="button"
        disabled={busy}
        onClick={(e) => {
          e.currentTarget.focus({ preventScroll: true });
          setActive(true);
        }}
      >
        更改唤起快捷键
      </button>
      {active && (
        <ShortcutDialog
          feature="clipboard"
          platform={platform}
          current={value}
          enabled={enabled}
          busy={busy}
          onClose={() => setActive(false)}
          onSave={commit}
        />
      )}
      <button
        type="button"
        disabled={busy || value === defaultKey}
        onClick={() => void commit(defaultKey, false)}
      >
        恢复默认
      </button>
    </div>
  );
}
function ShortcutTable() {
  const cmd = windows ? "Ctrl+" : "⌘";
  const enter = windows ? "Enter" : "↵";
  const sections: [string, [string, string][]][] = [
    [
      "分组",
      [
        ["历史记录", cmd + "1"],
        ["收藏夹", cmd + "2"],
        ["自定义分组", cmd + "3 – " + cmd + "9"],
        ["相邻分组", windows ? "Alt+← / Alt+→" : "⌘← / ⌘→"],
        ["循环切换", "Tab / Shift+Tab"],
        ["显示分组编号", windows ? "按住 Ctrl" : "按住 ⌘"],
      ],
    ],
    [
      "粘贴与复制",
      [
        ["粘贴", enter],
        ["粘贴为纯文本", windows ? "Shift+Enter" : "⇧↵"],
        ["快速粘贴", windows ? "Alt+1 – Alt+9" : "⌃1 – ⌃9"],
        ["显示卡片编号", windows ? "按住 Alt" : "按住 ⌃"],
        ["仅复制", cmd + "C"],
        ["编辑副本", cmd + "E"],
        ["粘贴副本", cmd + enter],
      ],
    ],
    [
      "卡片操作",
      [
        ["移动选择", "← → ↑ ↓"],
        ["卡片操作菜单", windows ? "Alt+↓ / Shift+F10" : "⌘↓"],
        ["展开或返回分组菜单", "→ / ←"],
        ["预览", "空格"],
        ["关闭预览", "Esc"],
        ["切换收藏", cmd + "D"],
        ["删除记录", windows ? "Delete / Backspace" : "⌫"],
        ["撤销删除", cmd + "Z"],
        ["多选", cmd + "单击 / Shift+空格"],
        ["连续多选", "Shift+单击 / Shift+方向键"],
      ],
    ],
    [
      "搜索与导航",
      [
        ["搜索", cmd + "F / 直接输入"],
        ["退出搜索编辑，保留结果", "Esc"],
        ["退出类型选择，保留筛选", "Esc"],
        [
          "搜索框与卡片切换",
          windows ? "F6 / Shift+F6" : "F6（部分键盘需按 fn）",
        ],
        ["打开设置", cmd + ","],
      ],
    ],
  ];
  return sections.map(([title, rows]) => (
    <section key={title} className="clipboard-key-section">
      <h2>{title}</h2>
      <table aria-label={title}>
        <tbody>
          {rows.map(([action, keys]) => (
            <tr key={action}>
              <th scope="row">{action}</th>
              <td>
                <kbd>{keys}</kbd>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  ));
}

function IgnoredApps({
  apps,
  save,
}: {
  apps: string[];
  save: (apps: string[]) => Promise<void>;
}) {
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState("");
  const [manual, setManual] = useState(false);
  const [icons, setIcons] = useState<Record<string, string | undefined>>({});
  const appList = JSON.stringify(apps);
  useEffect(() => {
    if (appList === "[]" || windows) return;
    let active = true;
    void fetchIgnoredAppIcons().then(
      (result) => {
        if (active) setIcons(result);
      },
      (e) => {
        if (active) setError(formatInvokeError(e));
      }
    );
    return () => {
      active = false;
    };
  }, [appList]);
  const add = async (value: string) => {
    const next = value.trim();
    setManual(false);
    if (!next) return;
    setName("");
    if (!apps.includes(next)) await save([...apps, next]);
  };
  const pick = async () => {
    setBusy(true);
    setError("");
    try {
      const app = await pickIgnoredApplication();
      if (app) await add(app);
    } catch (e) {
      setError(formatInvokeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="clipboard-ignore">
      <h2 className="font-medium">忽略应用程序</h2>
      <p className="text-xs text-text-secondary">
        不保存从以下应用程序复制的内容。
      </p>
      <div className="clipboard-ignore-list">
        <ul aria-label="已忽略的应用">
          {!apps.length && (
            <li className="px-3 py-4 text-xs text-text-muted">
              点击下方 + 选择应用
            </li>
          )}
          {apps.map((app) => (
            <li key={app}>
              <button
                type="button"
                aria-pressed={selected === app}
                onClick={() => setSelected(app)}
              >
                {typeof icons[app] === "string" ? (
                  <img src={icons[app]} alt="" width="26" height="26" />
                ) : (
                  <AppWindow
                    size={22}
                    aria-hidden="true"
                    className="text-text-secondary"
                  />
                )}
                <span>{app}</span>
              </button>
            </li>
          ))}
        </ul>
        <div className="clipboard-ignore-tools">
          <button
            type="button"
            aria-label="选择应用"
            title="选择应用"
            disabled={busy}
            onClick={() => void pick()}
          >
            <Plus size={16} />
          </button>
          <button
            type="button"
            aria-label="移除所选应用"
            title="移除所选应用"
            disabled={busy || !apps.includes(selected)}
            onClick={() => {
              setSelected("");
              void save(apps.filter((app) => app !== selected));
            }}
          >
            <Minus size={16} />
          </button>
          <button
            type="button"
            aria-expanded={manual}
            onClick={() => setManual(!manual)}
          >
            手动输入
          </button>
        </div>
      </div>
      {manual && (
        <input
          autoFocus
          aria-label="忽略应用"
          value={name}
          placeholder={
            "输入应用名，回车添加，例如 " +
            (windows ? "Notepad.exe" : "Editor.app")
          }
          onChange={(e) => setName(e.target.value)}
          onBlur={() => void add(name)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === "Enter") e.currentTarget.blur();
            if (e.key === "Escape") {
              setManual(false);
              setName("");
            }
          }}
        />
      )}
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </section>
  );
}

const scopes = [
  { value: "older_than_30d", keep: "保留最近 30 天", remove: "30 天前" },
  { value: "older_than_15d", keep: "保留最近 15 天", remove: "15 天前" },
  { value: "older_than_5d", keep: "保留最近 5 天", remove: "5 天前" },
  { value: "before_today", keep: "保留今天", remove: "今天之前" },
  { value: "older_than_1h", keep: "保留最近 1 小时", remove: "1 小时前" },
  { value: "older_than_10m", keep: "保留最近 10 分钟", remove: "10 分钟前" },
  { value: "all", keep: "仅保留收藏", remove: "全部非收藏" },
] as const;
function CleanupActions({ onDone }: { onDone: () => void }) {
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [scope, setScope] = useState<CleanupScope>("before_today");
  const [pending, setPending] = useState<CleanupPreview | null>(null);
  const label = scopes.find((item) => item.value === scope)!.remove;
  const preview = async () => {
    setBusy(true);
    setMessage("");
    try {
      const result = await previewClipboardCleanup(scope, false);
      if (result.affected_entries) setPending(result);
      else setMessage((scope === "all" ? "" : label) + "没有可删除的记录");
    } catch (e) {
      setMessage(formatInvokeError(e));
    } finally {
      setBusy(false);
    }
  };
  const remove = async () => {
    if (!pending || busy) return;
    setBusy(true);
    try {
      await confirmClipboardCleanup(pending.token);
      setMessage("已删除 " + pending.affected_entries + " 条记录");
      onDone();
    } catch (e) {
      setMessage(formatInvokeError(e));
    } finally {
      setBusy(false);
      setPending(null);
    }
  };
  return (
    <section className="mt-6 space-y-3 text-sm">
      <div className="clipboard-cleanup-controls">
        <div className="mr-auto">
          <h2 className="font-medium">清理旧记录</h2>
          <p className="text-xs text-text-secondary">
            选择要保留的时间范围，收藏始终保留。
          </p>
        </div>
        <select
          className="clipboard-select"
          aria-label="清理范围"
          value={scope}
          disabled={busy}
          onChange={(e) => {
            setScope(e.target.value as CleanupScope);
            setPending(null);
            setMessage("");
          }}
        >
          {scopes.map((item) => (
            <option key={item.value} value={item.value}>
              {item.keep}
            </option>
          ))}
        </select>
        <button
          type="button"
          className="clipboard-select"
          disabled={busy || !!pending}
          onClick={() => void preview()}
        >
          预览清理
        </button>
      </div>
      {pending && (
        <div className="clipboard-cleanup-confirm">
          <span role="alert">
            将删除 {label}的 {pending.affected_entries} 条记录，无法撤销。
          </span>
          <button
            type="button"
            disabled={busy}
            onClick={() => setPending(null)}
          >
            取消
          </button>
          <button
            type="button"
            className="text-error"
            disabled={busy}
            onClick={() => void remove()}
          >
            删除 {pending.affected_entries} 条
          </button>
        </div>
      )}
      <p role="status" className="text-xs text-text-secondary">
        {busy ? "处理中…" : message}
      </p>
    </section>
  );
}
