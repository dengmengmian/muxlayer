import { NetworkPager, pageStart, PAGE_SIZE } from "./NetworkPager";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { toast } from "@/components/common/Toast";
import { Button, Dot, Notice, useConfirm, type Tone } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { errorText, networkApi } from "@/lib/networkApi";
import { usePolling } from "@/lib/usePolling";
import { cn } from "@/lib/utils";
import type {
  ConfigIssue,
  GatewayStatus,
  Profile,
  ProxyGroup,
  ProxyNode,
  Rule,
  RuleSet,
  Target,
  TransparentCenterView,
  TransparentHostStatus,
} from "@/types/network";

/// 首次加载显示骨架，后续轮询静默刷新，轮询结果不会覆盖较新的手动刷新。
export function useResource<T>(
  load: () => Promise<T>,
  pollMs = 0,
  deps: readonly unknown[] = []
) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const seq = useRef(0);
  const loadRef = useRef(load);
  useEffect(() => {
    loadRef.current = load;
  });

  const run = useCallback(async (silent: boolean) => {
    const id = ++seq.current;
    if (!silent) setBusy(true);
    try {
      const value = await loadRef.current();
      if (id !== seq.current) return;
      setData(value);
      setError(null);
    } catch (reason) {
      if (id !== seq.current) return;
      setError(errorText(reason));
    } finally {
      if (id === seq.current) {
        setBusy(false);
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    seq.current += 1;
    setData(null);
    setError(null);
    setLoading(true);
    void run(true);
    return () => {
      seq.current += 1;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [run, ...deps]);

  const poll = useCallback(() => {
    void run(true);
  }, [run]);
  usePolling(poll, pollMs > 0 ? pollMs : 3_600_000);

  return {
    data,
    error,
    busy,
    loading,
    refresh: () => run(false),
    refreshSilent: () => run(true),
  };
}

export function isTransparentLive({ service, host }: TransparentCenterView) {
  // A connected extension can outlive its bridge. The control socket should
  // remain open even when no application is sending traffic.
  return (
    service.enabled &&
    service.gateway_ready &&
    service.bridge_running &&
    service.connected_clients > 0 &&
    host.connection_state === "connected"
  );
}

/// Truthful system-extension status derived only from host-reported fields;
/// never claims system approval unless the host reports activation.
export function extensionStatus(host: TransparentHostStatus): {
  labelKey: string;
  tone: Tone;
  ready: boolean;
} {
  if (!host.embedded) {
    return {
      labelKey: "net.transparent.extension_not_embedded",
      tone: "warn",
      ready: false,
    };
  }
  if (!host.host_entitlement || !host.system_extension_install_entitlement) {
    return {
      labelKey: "net.transparent.extension_permission_missing",
      tone: "warn",
      ready: false,
    };
  }
  if (
    ["will_activate_after_reboot", "deactivation_pending_reboot"].includes(
      host.activation_state
    )
  ) {
    return {
      labelKey: "net.takeover.state.reboot_required",
      tone: "warn",
      ready: false,
    };
  }
  if (
    ["needs_user_approval", "user_approval_required", "requesting"].includes(
      host.activation_state
    ) ||
    host.installed_state === "activated_waiting_for_user"
  ) {
    return {
      labelKey: "net.transparent.extension_pending",
      tone: "warn",
      ready: false,
    };
  }
  if (host.identity_match === false && host.installed_found) {
    return {
      labelKey: "net.transparent.extension_outdated",
      tone: "warn",
      ready: false,
    };
  }
  if (host.activation_state === "activated") {
    return {
      labelKey: "net.transparent.extension_ready",
      tone: "live",
      ready: true,
    };
  }
  if (host.configured && host.enabled) {
    return {
      labelKey: "net.transparent.extension_enabled",
      tone: "live",
      ready: true,
    };
  }
  if (host.configured) {
    return {
      labelKey: "net.transparent.extension_disabled",
      tone: "warn",
      ready: false,
    };
  }
  return {
    labelKey: "net.transparent.extension_not_installed",
    tone: "neutral",
    ready: false,
  };
}

export function takeoverModes(
  inbound: Profile["inbound"],
  t: ReturnType<typeof useI18n>["t"]
) {
  const modes: string[] = [];
  if (inbound.system_proxy) modes.push(t("net.proxy.system_proxy_col"));
  if (inbound.transparent_enabled) modes.push(t("net.transparent.title"));
  if (inbound.tun_enabled) modes.push("TUN");
  return modes;
}

export function useSubmit() {
  const [busy, setBusy] = useState(false);
  const run = useCallback(
    async (
      action: () => Promise<unknown>,
      success?: string
    ): Promise<boolean> => {
      setBusy(true);
      try {
        await action();
        if (success) toast("success", success);
        return true;
      } catch (reason) {
        toast("error", errorText(reason));
        return false;
      } finally {
        setBusy(false);
      }
    },
    []
  );
  return { busy, run };
}

export function ClearCaptureButton({
  onCleared,
  disabled,
}: {
  onCleared: () => Promise<void>;
  disabled: boolean;
}) {
  const { t } = useI18n();
  const [ask, dialog] = useConfirm();
  return (
    <>
      <Button
        kind="ghost"
        disabled={disabled}
        onClick={() =>
          ask({
            title: t("net.mitm.clear"),
            body: t("net.mitm.clear_warning"),
            confirmLabel: t("net.mitm.clear_confirm"),
            danger: true,
            run: async () => {
              await networkApi.httpsDebugClearCapture();
              await onCleared();
            },
          })
        }
      >
        {t("net.mitm.clear")}
      </Button>
      {dialog}
    </>
  );
}

export function newId(prefix: string): string {
  const bytes = new Uint8Array(6);
  crypto.getRandomValues(bytes);
  return `${prefix}_${Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")}`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${value >= 100 || index === 0 ? value.toFixed(0) : value.toFixed(1)} ${units[index]}`;
}

export function formatRate(bytesPerSec: number): string {
  return `${formatBytes(bytesPerSec)}/s`;
}

export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "0 ms";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)} s`;
  const minutes = Math.floor(seconds / 60);
  return `${minutes}m ${Math.round(seconds % 60)}s`;
}

export function formatTime(ms?: number | null): string {
  if (!ms) return "—";
  const date = new Date(ms);
  const pad = (value: number) => String(value).padStart(2, "0");
  // Locale-neutral 24h clock avoids mixed-language AM/PM words (e.g. 晚上)
  // in the English UI when the host system locale is Chinese.
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

export function Panel({
  title,
  hint,
  actions,
  children,
  className,
}: {
  title?: ReactNode;
  hint?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section
      aria-label={typeof title === "string" ? title : undefined}
      className={cn(
        "flex min-w-0 flex-col gap-3 rounded-[12px] border border-border bg-card p-4",
        className
      )}
    >
      {(title || actions) && (
        <div className="flex flex-wrap items-start gap-2">
          <div className="min-w-0 flex-1">
            {title && (
              <h2 className="text-sm font-semibold tracking-[-0.01em]">
                {title}
              </h2>
            )}
            {hint && (
              <p className="mt-0.5 text-xs text-text-secondary">{hint}</p>
            )}
          </div>
          {actions && (
            <div className="flex flex-none flex-wrap items-center gap-2">
              {actions}
            </div>
          )}
        </div>
      )}
      {children}
    </section>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return (
    <div className="rounded-lg border border-dashed border-border-strong px-4 py-6 text-center text-text-secondary">
      {children}
    </div>
  );
}

export function KeyValue({
  label,
  children,
  mono = false,
}: {
  label: string;
  children: ReactNode;
  mono?: boolean;
}) {
  return (
    <div className="flex items-baseline gap-3 border-t border-border py-2 text-[13px] first:border-t-0 first:pt-0 last:pb-0">
      <span className="w-[124px] flex-none text-text-secondary">{label}</span>
      <span
        className={cn(
          "min-w-0 flex-1 [overflow-wrap:anywhere] text-text-primary",
          mono && "font-mono text-xs"
        )}
      >
        {children}
      </span>
    </div>
  );
}

export function GatewayTone(state: GatewayStatus["state"]): {
  tone: Tone;
  labelKey: string;
} {
  switch (state) {
    case "running":
      return { tone: "live", labelKey: "net.state.running" };
    case "starting":
    case "recovering":
    case "stopping":
      return { tone: "wait", labelKey: `net.state.${state}` };
    case "failed":
      return { tone: "bad", labelKey: "net.state.failed" };
    default:
      return { tone: "neutral", labelKey: "net.state.disabled" };
  }
}

export function GatewayStateText({
  gateway,
  className,
}: {
  gateway: GatewayStatus;
  className?: string;
}) {
  const { t } = useI18n();
  const { tone, labelKey } = GatewayTone(gateway.state);
  return (
    <span className={cn("inline-flex items-center gap-1.5", className)}>
      <Dot tone={tone} />
      <span>{t(labelKey)}</span>
      {gateway.listen && (
        <code className="font-mono text-xs text-text-secondary">
          {gateway.listen}
        </code>
      )}
    </span>
  );
}

export function IssueList({ issues }: { issues: ConfigIssue[] }) {
  const { locale } = useI18n();
  if (issues.length === 0) return null;
  return (
    <div className="flex flex-col gap-1.5">
      {issues.map((issue, index) => (
        <Notice
          key={`${issue.code}-${issue.field}-${index}`}
          tone={
            issue.severity === "blocking"
              ? "bad"
              : issue.severity === "warning"
                ? "warn"
                : "neutral"
          }
        >
          <span>{localizeIssue(issue, locale)}</span>
          <span className="ml-2 font-mono text-[11px] opacity-70">
            {issue.code} · {issue.field}
          </span>
        </Notice>
      ))}
    </div>
  );
}

export function targetKey(target: Target): string {
  switch (target.kind) {
    case "direct":
      return "direct";
    case "reject":
      return "reject";
    case "outbound":
      return `outbound:${target.id ?? ""}`;
    case "group":
      return `group:${target.id ?? ""}`;
  }
}

export function targetFromKey(key: string): Target {
  if (key.startsWith("outbound:")) {
    return { kind: "outbound", id: key.slice("outbound:".length) };
  }
  if (key.startsWith("group:")) {
    return { kind: "group", id: key.slice("group:".length) };
  }
  if (key === "reject") return { kind: "reject" };
  return { kind: "direct" };
}

export function TargetSelect({
  value,
  onChange,
  nodes,
  groups,
  allowReject = true,
  onInherit,
  label,
  placeholder,
}: {
  value: Target | null | undefined;
  onChange: (target: Target) => void;
  nodes: { id: string; label: string }[];
  groups: { id: string; name: string }[];
  allowReject?: boolean;
  onInherit?: () => void;
  label: string;
  /// Optional empty option shown when no target is selected yet, so a
  /// not-yet-chosen exit is never displayed as DIRECT by accident.
  placeholder?: string;
}) {
  const { t } = useI18n();
  return (
    <select
      aria-label={label}
      className="form-input h-8 py-1"
      value={
        value
          ? targetKey(value)
          : onInherit
            ? "inherit"
            : placeholder
              ? ""
              : "direct"
      }
      onChange={(event) => {
        if (event.target.value === "") return;
        if (event.target.value === "inherit") return onInherit?.();
        onChange(targetFromKey(event.target.value));
      }}
    >
      {onInherit && <option value="inherit">{t("net.ai.inherit")}</option>}
      {placeholder && !value && <option value="">{placeholder}</option>}
      <option value="direct">{t("net.rules.target_direct")}</option>
      {allowReject && (
        <option value="reject">{t("net.rules.target_reject")}</option>
      )}
      {groups.map((group) => (
        <option key={group.id} value={`group:${group.id}`}>
          {group.name}
        </option>
      ))}
      {nodes.map((node) => (
        <option key={node.id} value={`outbound:${node.id}`}>
          {node.label}
        </option>
      ))}
    </select>
  );
}

export const RULE_KINDS = [
  "domain",
  "domain_suffix",
  "domain_keyword",
  "ip_cidr",
  "port",
  "process_name",
  "process_path",
  "rule_set",
] as const;

export function ruleKindLabel(kind: string): string {
  switch (kind) {
    case "domain":
      return "DOMAIN";
    case "domain_suffix":
      return "DOMAIN-SUFFIX";
    case "domain_keyword":
      return "DOMAIN-KEYWORD";
    case "ip_cidr":
      return "IP-CIDR";
    case "port":
      return "PORT";
    case "process_name":
      return "PROCESS-NAME";
    case "process_path":
      return "PROCESS-PATH";
    case "rule_set":
      return "RULE-SET";
    default:
      return kind;
  }
}

export function focusMatchedRule(element: HTMLDivElement | null) {
  element?.focus();
}

export function RuleEditor({
  initialPage = 1,
  rules,
  onChange,
  nodes,
  groups,
  ruleSets,
  showProcessName = false,
  allowReorder = false,
  focusId,
  hits,
}: {
  initialPage?: number;
  rules: Rule[];
  onChange: (rules: Rule[]) => void;
  nodes: { id: string; label: string }[];
  groups: { id: string; name: string }[];
  ruleSets: RuleSet[];
  showProcessName?: boolean;
  allowReorder?: boolean;
  focusId?: string | null;
  hits?: Record<string, number>;
}) {
  const { t } = useI18n();
  const [page, setPage] = useState(initialPage);
  const focusIndex = focusId
    ? rules.findIndex((rule) => rule.id === focusId)
    : -1;
  useEffect(() => {
    if (focusIndex >= 0) setPage(Math.floor(focusIndex / PAGE_SIZE) + 1);
  }, [focusIndex]);
  const offset = pageStart(rules.length, page);
  const visibleRules = rules.slice(offset, offset + PAGE_SIZE);
  // rule_set 必须有可选规则集，否则先隐藏该选项，避免产生必然阻断的规则。
  const availableKinds = RULE_KINDS.filter((kind) => {
    if (kind === "process_name" || kind === "process_path") {
      return showProcessName;
    }
    if (kind === "rule_set") return ruleSets.length > 0;
    return true;
  });
  const update = (index: number, patch: Partial<Rule>) =>
    onChange(
      rules.map((rule, i) => (i === index ? { ...rule, ...patch } : rule))
    );
  const move = (index: number, delta: number) => {
    const next = [...rules];
    const target = index + delta;
    if (target < 0 || target >= next.length) return;
    [next[index], next[target]] = [next[target], next[index]];
    onChange(next);
    setPage(Math.floor(target / PAGE_SIZE) + 1);
  };
  return (
    <div className="flex flex-col gap-2">
      {rules.length === 0 && <Empty>{t("net.rules.no_rules")}</Empty>}
      {visibleRules.map((rule, localIndex) => {
        const index = offset + localIndex;
        return (
          <div
            key={rule.id}
            aria-current={rule.id === focusId ? "true" : undefined}
            ref={rule.id === focusId ? focusMatchedRule : undefined}
            tabIndex={rule.id === focusId ? -1 : undefined}
            className="grid scroll-m-4 rounded-md aria-current:bg-selected aria-current:ring-1 aria-current:ring-accent grid-cols-[auto_minmax(126px,150px)_minmax(120px,1fr)_minmax(120px,180px)_auto] items-center gap-2"
          >
            <input
              type="checkbox"
              aria-label={`${t("net.rules.enabled")} ${index + 1}`}
              checked={rule.enabled}
              onChange={(event) =>
                update(index, { enabled: event.target.checked })
              }
            />
            <select
              aria-label={t("net.rules.kind")}
              className="form-input h-8 py-1"
              value={rule.kind}
              onChange={(event) =>
                onChange(
                  rules.map((r, i) =>
                    i === index
                      ? {
                          ...r,
                          kind: event.target.value,
                          value:
                            event.target.value === "rule_set"
                              ? (ruleSets[0]?.id ?? r.value)
                              : "",
                        }
                      : r
                  )
                )
              }
            >
              {availableKinds.map((kind) => (
                <option key={kind} value={kind}>
                  {ruleKindLabel(kind)}
                </option>
              ))}
              {!availableKinds.includes(rule.kind as never) && (
                <option value={rule.kind}>{ruleKindLabel(rule.kind)}</option>
              )}
            </select>
            {rule.kind === "rule_set" ? (
              <select
                aria-label={t("net.rules.value")}
                className="form-input h-8 py-1"
                value={rule.value}
                onChange={(event) =>
                  update(index, { value: event.target.value })
                }
              >
                {ruleSets.map((set) => (
                  <option key={set.id} value={set.id}>
                    {set.name}
                  </option>
                ))}
              </select>
            ) : (
              <input
                aria-label={t("net.rules.value")}
                className="form-input h-8 py-1 font-mono text-xs"
                value={rule.value}
                placeholder="example.com"
                onChange={(event) =>
                  update(index, { value: event.target.value })
                }
              />
            )}
            <div className="min-w-0">
              <TargetSelect
                label={t("net.rules.target")}
                value={rule.target}
                nodes={nodes}
                groups={groups}
                onChange={(target) => update(index, { target })}
              />
            </div>
            <div className="flex items-center gap-1">
              {hits && (
                <span
                  className="mr-1 whitespace-nowrap text-[11px] text-text-muted"
                  title={t("net.rules.hits")}
                >
                  {t("net.rules.hits")} {hits[rule.id] ?? 0}
                </span>
              )}
              {allowReorder && (
                <>
                  <Button
                    kind="ghost"
                    aria-label={t("net.rules.move_up")}
                    title={t("net.rules.move_up")}
                    disabled={index === 0}
                    onClick={() => move(index, -1)}
                  >
                    ↑
                  </Button>
                  <Button
                    kind="ghost"
                    aria-label={t("net.rules.move_down")}
                    title={t("net.rules.move_down")}
                    disabled={index === rules.length - 1}
                    onClick={() => move(index, 1)}
                  >
                    ↓
                  </Button>
                </>
              )}
              <Button
                kind="ghost"
                aria-label={t("net.delete")}
                title={t("net.delete")}
                onClick={() => onChange(rules.filter((_, i) => i !== index))}
              >
                {t("net.delete")}
              </Button>
            </div>
          </div>
        );
      })}
      <NetworkPager page={page} total={rules.length} onChange={setPage} />
      <div>
        <Button
          onClick={() => {
            setPage(Math.floor(rules.length / PAGE_SIZE) + 1);
            onChange([
              ...rules,
              {
                id: newId("rule"),
                kind: "domain_suffix",
                value: "",
                target: { kind: "direct" },
                enabled: true,
              },
            ]);
          }}
        >
          {t("net.rules.add_rule")}
        </Button>
      </div>
    </div>
  );
}

const BACKEND_EN: Record<string, string> = {
  尚未采样系统观测: "System observation has not sampled yet",
  本机回环: "Loopback",
  未知应用: "Unknown app",
  "仅系统观测：连接未经过网络网关接管，无法在此断开":
    "Observed only: not routed through the proxy gateway; cannot disconnect here",
  "监听套接字没有远端连接，不可断开":
    "Listening socket has no remote connection; cannot disconnect",
  "系统代理已指向 MeshVia 本地入口。":
    "System proxy points to the local proxy ingress.",
  "系统代理未接管。": "System proxy is not taken over.",
  "系统代理当前由其他应用占用；接管会临时覆盖它并保存原设置。":
    "System proxy is currently used by another app; taking over snapshots and temporarily overrides it.",
  "MeshVia 设置的系统代理已被其他应用修改；当前流量不会按 MeshVia 规则转发。":
    "The system proxy set by MuxLayer was changed by another app; traffic is not routed by MuxLayer rules.",
  "代理连接与系统观测连接分别来自网关追踪器与系统套接字枚举，可能存在同一连接的两条视图，不会被合并为同一事实":
    "Proxy-controlled and system-observed connections come from the gateway tracker and the OS socket table; the same connection may appear twice and is never merged as one fact.",
  "连接建立后按当前应用策略转发；不遵循代理设置的应用不会被系统透明接管":
    "Connections follow the app policy once sent to the dedicated ingress; apps ignoring proxy settings are not transparently intercepted",
  "系统级透明拦截需要 Apple Network Extension 授权，当前版本未启用":
    "System-wide transparent interception needs an Apple Network Extension authorization, not enabled in this build",
  系统关键进程: "Critical system process",
  系统进程: "System process",
  当前应用: "This app",
  其他用户的进程: "Process owned by another user",
  进程身份已变化: "Process identity changed",
};

/// Translate known backend limitation/status strings for the English UI. Unknown
/// technical details pass through untouched instead of being guessed.
export function localizeBackend(text: string, locale: string): string {
  if (!text) return text;
  const exact = BACKEND_EN[text];
  if (exact) return locale === "en" ? exact : text;
  if (locale !== "en") return text;
  if (text.startsWith("应用 ") && text.includes(" → ")) {
    return text.replace("应用 ", "App ");
  }
  if (text.startsWith("netstat 未返回连接数据")) {
    const protocols = text.match(/；([^；]+) 连接来自 lsof 枚举/)?.[1] ?? "";
    const prefix = protocols ? `${protocols.toUpperCase()} ` : "";
    return `netstat returned no connection data (system privacy or permission restriction); ${prefix}connections come from lsof enumeration and per-connection byte counters are unavailable`;
  }
  if (text.includes("系统观测约每 2 秒采样一次")) {
    return "System observation samples about every 2 seconds; very short connections may be missed.";
  }
  if (text.includes("连接来自 lsof 枚举")) {
    return text.replace(
      "连接来自 lsof 枚举，连接级上下行字节不可用",
      "connections come from lsof; per-connection byte counters are unavailable"
    );
  }
  if (text.startsWith("netstat ") && text.includes("未返回连接数据")) {
    return `${text.replace("未返回连接数据", "returned no connection data")}`;
  }
  if (text.includes("未返回连接数据")) {
    return text
      .replace(
        /netstat (\w+) 未返回连接数据/g,
        "netstat $1 returned no connection data"
      )
      .replace(/lsof (\w+) 返回失败状态/g, "lsof $1 failed with status")
      .replace(/lsof (\w+) 不可用/g, "lsof $1 unavailable")
      .replace(/与 /g, " and ")
      .replace(/均未返回连接数据/g, "both returned no connection data");
  }
  return text;
}

const ISSUE_EN_EXACT: Record<string, string> = {
  "allow-lan 已转换：LAN 代理默认关闭，不随导入启用":
    "allow-lan converted: LAN proxy stays off and is not enabled by import",
  "已忽略 allow-lan: true：外部配置不会自动开放 LAN 代理（原生默认关闭，需认证后手动开启）":
    "Ignored allow-lan: true; imported configs never open a LAN proxy automatically (off by default, requires auth and manual opt-in)",
  "已识别 proxy-providers，但 M1 不会自动拉取或执行外部提供者；其节点未导入":
    "proxy-providers recognized, but M1 does not fetch or run external providers; its nodes were not imported",
  "proxy-providers 不是映射，已忽略":
    "proxy-providers is not a mapping and was ignored",
  "未找到 MATCH/FINAL 规则；未匹配流量按 DIRECT 处理":
    "No MATCH/FINAL rule found; unmatched traffic is handled as DIRECT",
  "Clash 使用了不同的 port/socks-port；原生入口为单一 Mixed 端口（HTTP + SOCKS5），已按 mixed-port 生效":
    "Clash uses a different port/socks-port; the native ingress is one mixed port (HTTP + SOCKS5), applied with mixed-port",
  "Clash 的 HTTP 与 SOCKS 端口不同；原生入口为单一 Mixed 端口，已按 port 生效（SOCKS5 也在同一端口）":
    "Clash HTTP and SOCKS ports differ; the native ingress is one mixed port, applied with port (SOCKS5 shares the same port)",
  "端口已转换为原生 Mixed 入口端口":
    "Port converted to the native mixed ingress port",
  "tun.enable=false，仅保留元数据": "tun.enable=false is kept as metadata only",
  "Clash TUN 配置不会自动启用；MuxLayer 的 TUN 需用户单独授权与验证，当前保持关闭":
    "Clash TUN config is not enabled automatically; MuxLayer TUN needs separate authorization and validation and stays off",
  "已识别外部控制端口配置，M1 不会开放任何 Clash 兼容控制端口":
    "External controller config recognized; M1 opens no Clash-compatible controller port",
  "已忽略 Clash API secret（不开放控制端口，不会写入日志）":
    "Clash API secret ignored (no controller port is opened and nothing is written to logs)",
  "配置包含 Clash 脚本，M1 不会执行外部 Clash 脚本，无法保证行为一致":
    "Config contains Clash scripts; M1 never runs external Clash scripts, so behavior cannot be guaranteed",
  "配置包含 Clash hosts 覆写，M1 未转换 hosts 覆写，可能导致解析走向不同":
    "Config contains Clash hosts overrides; M1 did not convert them and DNS routing may differ",
  "已识别 sniffer 配置；M1 不启用协议嗅探（行为差异已记录）":
    "sniffer config recognized; M1 does not enable protocol sniffing (behavior difference recorded)",
  "proxies 必须是列表": "proxies must be a list",
  代理条目不是映射: "Proxy entry is not a mapping",
  "代理条目缺少 name": "Proxy entry is missing name",
  "rules 必须是列表": "rules must be a list",
  规则条目不是字符串: "Rule entry is not a string",
  "mixed-port 超出范围": "mixed-port is out of range",
  端口超出范围: "Port is out of range",
};

/// Translate known Clash import issues for the English UI by stable code.
/// Unknown messages pass through unchanged rather than being guessed.
export function localizeIssue(
  issue: Pick<ConfigIssue, "code" | "field" | "message">,
  locale: string
): string {
  const text = issue.message;
  if (locale !== "en") return text;
  const exact = ISSUE_EN_EXACT[text];
  if (exact) return exact;
  let match = text.match(/^节点 (.+?)：协议 (\S+) 在 M1 不支持，未导入$/);
  if (match) {
    return `Node ${match[1]}: protocol ${match[2]} is unsupported in M1 and was skipped`;
  }
  match = text.match(/^协议 (\S+) 在 M1 不支持，已跳过$/);
  if (match) {
    return `Protocol ${match[1]} is unsupported in M1 and was skipped`;
  }
  match = text.match(
    /^节点 (.+?)：Clash http 映射为 HTTP CONNECT 隧道（不支持 absolute-form 明文转发）$/
  );
  if (match) {
    return `Node ${match[1]}: Clash http maps to an HTTP CONNECT tunnel (absolute-form plaintext forwarding is not supported)`;
  }
  match = text.match(
    /^节点 (.+?)：Trojan UDP 转发在 M1 不支持（UDP 连接会明确失败）$/
  );
  if (match) {
    return `Node ${match[1]}: Trojan UDP forwarding is unsupported in M1 (UDP connections fail explicitly)`;
  }
  match = text.match(/^字段 (.+) 仅保留元数据$/);
  if (match) return `Field ${match[1]} is kept as metadata only`;
  match = text.match(/^未识别的顶层字段 (.+) 已保留为元数据，未生效$/);
  if (match) {
    return `Unrecognized top-level field ${match[1]} is kept as metadata only and has no effect`;
  }
  match = text.match(
    /^PROCESS-NAME (.+?) 已转换为应用策略（应用策略优先于全局规则，存在优先级差异）$/
  );
  if (match) {
    return `PROCESS-NAME ${match[1]} converted to an app policy (app policies run before global rules; precedence differs)`;
  }
  match = text.match(/^订阅中的 (.+) 不会导入，仅使用其中的节点$/);
  if (match) {
    return `Sections ${match[1]} in the subscription are not imported; only its nodes are used`;
  }
  match = text.match(/^节点 (.+?) 的 Trojan (\S+) 传输选项在 M1 不支持$/);
  if (match) {
    return `Node ${match[1]}: Trojan ${match[2]} transport options are unsupported in M1`;
  }
  match = text.match(
    /^节点 (.+?) 设置了 skip-cert-verify: true；M1 不允许关闭上游 TLS 证书校验，无法生效$/
  );
  if (match) {
    return `Node ${match[1]} sets skip-cert-verify: true; M1 never disables upstream TLS verification, so it cannot take effect`;
  }
  return localizeBackend(text, locale);
}

export function useLocalize() {
  const { locale } = useI18n();
  return (text: string | null | undefined) =>
    text ? localizeBackend(text, locale) : "";
}

const appIconCache = new Map<string, Promise<string | null>>();

export function AppIcon({
  identityKey,
  label,
  size = 28,
}: {
  identityKey?: string | null;
  label: string;
  size?: number;
}) {
  const [src, setSrc] = useState<string | null>(() => null);
  useEffect(() => {
    if (!identityKey) return;
    let alive = true;
    let promise = appIconCache.get(identityKey);
    if (!promise) {
      promise = networkApi.appIcon(identityKey).catch(() => null);
      appIconCache.set(identityKey, promise);
    }
    void promise.then((value) => {
      if (alive) setSrc(value ?? null);
    });
    return () => {
      alive = false;
    };
  }, [identityKey]);
  const initial = (label.trim()[0] ?? "?").toUpperCase();
  return (
    <span
      aria-hidden="true"
      className="flex flex-none items-center justify-center overflow-hidden rounded-[7px] bg-card-secondary text-xs font-semibold text-text-secondary shadow-hairline"
      style={{ width: size, height: size }}
    >
      {src ? (
        <img
          src={src}
          alt=""
          width={size}
          height={size}
          className="h-full w-full object-cover"
        />
      ) : (
        initial
      )}
    </span>
  );
}

export function targetLabel(
  target: Target | null | undefined,
  profile: {
    nodes: { id: string; label: string; enabled: boolean }[];
    groups: { id: string; name: string }[];
  } | null
): string {
  if (!target) return "—";
  switch (target.kind) {
    case "direct":
      return "DIRECT";
    case "reject":
      return "REJECT";
    case "outbound":
      return (
        profile?.nodes.find((node) => node.id === target.id)?.label ??
        target.id ??
        "—"
      );
    case "group":
      return (
        profile?.groups.find((group) => group.id === target.id)?.name ??
        target.id ??
        "—"
      );
  }
}

const NETWORK_CHANGED_EVENT = "muxlayer-network-changed";

/// Broadcast that the shared proxy/runtime state changed (connect, disconnect,
/// profile switch) so sibling pages refresh immediately instead of waiting
/// for their next poll tick.
export function notifyNetworkChanged() {
  window.dispatchEvent(new Event(NETWORK_CHANGED_EVENT));
}

export function useNetworkChanged(callback: () => void) {
  const ref = useRef(callback);
  useEffect(() => {
    ref.current = callback;
  });
  useEffect(() => {
    const listener = () => ref.current();
    window.addEventListener(NETWORK_CHANGED_EVENT, listener);
    return () => window.removeEventListener(NETWORK_CHANGED_EVENT, listener);
  }, []);
}

export function configNodes(nodes: ProxyNode[] | undefined) {
  return (nodes ?? [])
    .filter((node) => node.enabled)
    .map((node) => ({ id: node.id, label: node.label }));
}

export function configGroups(groups: ProxyGroup[] | undefined) {
  return (groups ?? [])
    .filter((group) => group.enabled)
    .map((group) => ({ id: group.id, name: group.name }));
}
