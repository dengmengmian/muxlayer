import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { toast } from "@/components/common/Toast";
import { Button, Dot, Notice, type Tone } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { errorText } from "@/lib/networkApi";
import { usePolling } from "@/lib/usePolling";
import { cn } from "@/lib/utils";
import type {
  ConfigIssue,
  GatewayStatus,
  ProxyGroup,
  ProxyNode,
  Rule,
  RuleSet,
  Target,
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
  return `${minutes} 分 ${Math.round(seconds % 60)} 秒`;
}

export function formatTime(ms?: number | null): string {
  if (!ms) return "—";
  return new Date(ms).toLocaleTimeString();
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
          <span>{issue.message}</span>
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
  label,
}: {
  value: Target | null | undefined;
  onChange: (target: Target) => void;
  nodes: { id: string; label: string }[];
  groups: { id: string; name: string }[];
  allowReject?: boolean;
  label: string;
}) {
  const { t } = useI18n();
  return (
    <select
      aria-label={label}
      className="form-input h-8 py-1"
      value={value ? targetKey(value) : "direct"}
      onChange={(event) => onChange(targetFromKey(event.target.value))}
    >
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
    case "rule_set":
      return "RULE-SET";
    default:
      return kind;
  }
}

export function RuleEditor({
  rules,
  onChange,
  nodes,
  groups,
  ruleSets,
  showProcessName = true,
  allowReorder = false,
}: {
  rules: Rule[];
  onChange: (rules: Rule[]) => void;
  nodes: { id: string; label: string }[];
  groups: { id: string; name: string }[];
  ruleSets: RuleSet[];
  showProcessName?: boolean;
  allowReorder?: boolean;
}) {
  const { t } = useI18n();
  // rule_set 必须有可选规则集，否则先隐藏该选项，避免产生必然阻断的规则。
  const availableKinds = RULE_KINDS.filter((kind) => {
    if (kind === "process_name") return showProcessName;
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
  };
  return (
    <div className="flex flex-col gap-2">
      {rules.length === 0 && <Empty>{t("net.rules.no_rules")}</Empty>}
      {rules.map((rule, index) => (
        <div
          key={rule.id}
          className="grid grid-cols-[auto_minmax(126px,150px)_minmax(120px,1fr)_minmax(120px,180px)_auto] items-center gap-2"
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
              onChange={(event) => update(index, { value: event.target.value })}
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
              onChange={(event) => update(index, { value: event.target.value })}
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
              删除
            </Button>
          </div>
        </div>
      ))}
      <div>
        <Button
          onClick={() =>
            onChange([
              ...rules,
              {
                id: newId("rule"),
                kind: "domain_suffix",
                value: "",
                target: { kind: "direct" },
                enabled: true,
              },
            ])
          }
        >
          {t("net.rules.add_rule")}
        </Button>
      </div>
    </div>
  );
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
