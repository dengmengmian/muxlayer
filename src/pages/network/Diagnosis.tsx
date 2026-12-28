import { useEffect, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  ChevronRight,
  Loader2,
  RotateCw,
} from "lucide-react";
import { useNavigate } from "react-router-dom";
import { Button, Notice } from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { useI18n } from "@/lib/i18n";
import { errorText, networkApi } from "@/lib/networkApi";
import { cn } from "@/lib/utils";
import type { DiagnosticCheck as Check, Profile } from "@/types/network";
import { NetworkDrawer } from "./NetworkDrawer";
import { notifyNetworkChanged } from "./shared";

const order: Check["state"][] = [
  "error",
  "warning",
  "unknown",
  "normal",
  "skipped",
];
const tone = {
  error: "text-error",
  warning: "text-warning",
  normal: "text-gateway",
  unknown: "text-text-secondary",
  skipped: "text-text-muted",
};

export function Diagnosis({ close }: { close: () => void }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [attempt, retry] = useState(0);
  const [checks, setChecks] = useState<Check[]>([]);
  const [finished, finish] = useState("");
  const [error, setError] = useState("");
  const [expanded, expand] = useState<string[]>([]);
  const [profile, choose] = useState<Profile | null>(null);
  const [candidate, select] = useState("");
  const [busy, setBusy] = useState(false);
  const runAgain = () => {
    choose(null);
    select("");
    expand([]);
    setChecks([]);
    finish("");
    setError("");
    retry((n) => n + 1);
  };
  useEffect(() => {
    const controller = new AbortController();
    const id = crypto.randomUUID();
    let pending = false;
    const active = () => pending && !controller.signal.aborted;
    queueMicrotask(async () => {
      if (controller.signal.aborted) return;
      pending = true;
      try {
        const data = await networkApi.diagnose(
          id,
          (item) => {
            if (active())
              setChecks((previous) => [
                ...previous.filter((v) => v.key !== item.key),
                item,
              ]);
          },
          controller.signal
        );
        if (active()) setChecks(data);
      } catch (e) {
        if (active()) {
          setChecks([]);
          setError(
            (e as { code?: string })?.code === "diagnosis_changed"
              ? "stale"
              : "failed"
          );
        }
      } finally {
        if (active()) finish(new Date().toLocaleTimeString());
        pending = false;
      }
    });
    return () => {
      controller.abort();
      if (pending)
        void networkApi
          .cancelDiagnosis(id)
          .catch((e) => toast("error", errorText(e)));
    };
  }, [attempt]);
  const ordered = [...checks].sort(
    (a, b) => order.indexOf(a.state) - order.indexOf(b.state)
  );
  const issue = ordered.find(
    (v) => v.state !== "normal" && v.state !== "skipped"
  );
  const targets = issue?.evidence.targets;
  const affectedNode =
    issue?.key === "node"
      ? issue.evidence.node
      : issue?.key === "access" && Array.isArray(targets)
        ? targets[0]?.node
        : null;
  const complete =
    checks.length === 8 && checks.every((v) => v.state === "normal");
  const all = checks.length > 0 && expanded.length === checks.length;
  const noNodes = checks.some((item) => item.reason === "noNodes");
  const title = !finished
    ? "running"
    : error ||
      issue?.reason ||
      (complete
        ? "good"
        : checks.length < 8
          ? "incomplete"
          : noNodes
            ? "noNodes"
            : "mixed");
  const tip =
    issue?.key === "dns"
      ? "helpDns"
      : issue?.key === "access" || issue?.key === "node"
        ? "helpNode"
        : issue?.key === "internet"
          ? "helpInternet"
          : complete
            ? "helpNormal"
            : "helpOther";
  const go = (page: string) => {
    close();
    navigate("/network/" + page);
  };
  const act = async (action: NonNullable<Check["action"]>) => {
    if (busy) return;
    setBusy(true);
    try {
      if (action === "extensions") {
        await networkApi.openExtensionSettings();
        return;
      }
      if (action === "start") {
        const result = await networkApi.setConnected(true, false);
        if (result.warnings.length)
          toast("warning", result.warnings.join(" · "));
      } else if (action === "proxy") {
        if (!profile) {
          const current = await networkApi.getActiveProfile();
          if (
            !current.nodes.some(
              (n) => n.enabled && n.id !== current.runtime.default_target.id
            )
          ) {
            toast("warning", t("net.check.noOther"));
            go("proxy");
            return;
          }
          choose(current);
          return;
        }
        if (!candidate) return;
        const current = await networkApi.getActiveProfile();
        if (
          current.id !== profile.id ||
          current.revision !== profile.revision
        ) {
          choose(null);
          select("");
          toast("warning", t("net.check.stale"));
          return;
        }
        await networkApi.saveProfile({
          ...current,
          runtime: {
            ...current.runtime,
            default_target: { kind: "outbound", id: candidate },
          },
        });
      } else {
        go(action);
        return;
      }
      notifyNetworkChanged();
      runAgain();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const actionButton = (item: Check) => {
    const action = item.action;
    return action && finished && !(profile && action === "proxy") ? (
      <Button
        kind={item === issue ? "primary" : "default"}
        disabled={busy}
        onClick={() => void act(action)}
      >
        {t(`net.check.go.${action}`)}
      </Button>
    ) : null;
  };
  return (
    <NetworkDrawer close={close} title={t("net.tab.diagnostics")}>
      <div className="flex min-h-full flex-col gap-5">
        <section
          role="status"
          className={cn(
            "flex gap-3 rounded-xl border p-4",
            !finished
              ? "border-border"
              : issue || error
                ? "border-warning/25 bg-warning/5"
                : complete
                  ? "border-gateway/25 bg-gateway/5"
                  : "border-border bg-card-secondary"
          )}
        >
          {!finished ? (
            <Loader2 className="size-5 shrink-0 animate-spin" />
          ) : issue || error ? (
            <AlertCircle className="size-5 shrink-0 text-warning" />
          ) : complete ? (
            <CheckCircle2 className="size-5 shrink-0 text-gateway" />
          ) : null}
          <div className="min-w-0 space-y-2">
            <h3 className="text-sm font-semibold">
              {finished &&
                typeof affectedNode === "string" &&
                affectedNode + " · "}
              {t(`net.check.${title}`)}
            </h3>
            {!finished ? (
              <p className="text-xs text-text-secondary">{checks.length} / 8</p>
            ) : (
              !error && (
                <p className="text-[13px] text-text-secondary">
                  {t(`net.check.${tip}`)}
                </p>
              )
            )}
            {issue && actionButton(issue)}
            {finished &&
              checks.some(
                (item) => item.key === "node" && item.state === "warning"
              ) && (
                <Button kind="ghost" onClick={() => go("subscriptions")}>
                  {t("net.check.subscriptions")}
                </Button>
              )}
          </div>
        </section>
        {profile && (
          <div className="space-y-2">
            <Notice>{t("net.check.untested")}</Notice>
            <select
              className="w-full rounded-lg border border-border bg-card p-2 text-sm"
              aria-label={t("net.check.go.proxy")}
              value={candidate}
              onChange={(e) => select(e.target.value)}
            >
              <option value="">{t("net.check.go.proxy")}</option>
              {profile.nodes
                .filter(
                  (n) => n.enabled && n.id !== profile.runtime.default_target.id
                )
                .map((n) => (
                  <option key={n.id} value={n.id}>
                    {n.label}
                  </option>
                ))}
            </select>
            <Button
              disabled={!candidate || busy}
              onClick={() => void act("proxy")}
            >
              {t("net.check.change")}
            </Button>
          </div>
        )}
        {!!checks.length && (
          <div>
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2 text-xs">
              <span>
                {(["normal", "error", "warning", "unknown", "skipped"] as const)
                  .flatMap((state) => {
                    const n = checks.filter((v) => v.state === state).length;
                    return n
                      ? [
                          t("net.check.summary", {
                            n,
                            state: t(`net.check.${state}`),
                          }),
                        ]
                      : [];
                  })
                  .join(" · ")}
              </span>
              <button
                className="link"
                onClick={() => expand(all ? [] : checks.map((c) => c.key))}
              >
                {t(all ? "net.check.fold" : "net.check.all")}
              </button>
            </div>
            <div className="divide-y divide-border rounded-xl border border-border">
              {ordered.map((item) => (
                <details
                  className="group px-4"
                  key={item.key}
                  open={expanded.includes(item.key)}
                >
                  <summary
                    className="flex cursor-pointer list-none items-center gap-2 py-2.5 text-[13px] [&::-webkit-details-marker]:hidden"
                    onClick={(e) => {
                      e.preventDefault();
                      expand((keys) =>
                        keys.includes(item.key)
                          ? keys.filter((k) => k !== item.key)
                          : [...keys, item.key]
                      );
                    }}
                  >
                    <span className="min-w-0 flex-1 font-medium">
                      {t(`net.check.${item.key}`)}
                      <span className="mt-0.5 block text-xs font-normal text-text-secondary">
                        {t(`net.check.${item.reason}`)}
                      </span>
                    </span>
                    <span className={tone[item.state]}>
                      {t(`net.check.${item.state}`)}
                    </span>
                    <ChevronRight className="size-4 text-text-muted group-open:rotate-90" />
                  </summary>
                  <div className="space-y-2 pb-3 text-xs text-text-secondary">
                    {expanded.includes(item.key) &&
                      (Object.keys(item.evidence).length > 0 ? (
                        <dl className="divide-y divide-border rounded-lg bg-card-secondary px-3 font-mono">
                          {Object.entries(item.evidence).map(([key, value]) => (
                            <div
                              className="flex flex-wrap items-start gap-x-3 gap-y-1 py-2"
                              key={key}
                            >
                              <dt className="min-w-20 font-medium text-text-primary">
                                {key}
                              </dt>
                              <dd className="min-w-0 flex-1 basis-48 whitespace-pre-wrap">
                                {typeof value === "object" && value !== null
                                  ? JSON.stringify(value, null, 2)
                                  : String(value ?? "—")}
                              </dd>
                            </div>
                          ))}
                        </dl>
                      ) : (
                        <p>{t("net.check.noEvidence")}</p>
                      ))}
                    {item !== issue && actionButton(item)}
                  </div>
                </details>
              ))}
            </div>
          </div>
        )}
        <div className="mt-auto flex flex-wrap items-center justify-between gap-2 border-t border-border pt-4">
          <div className="space-y-1 text-xs text-text-secondary">
            {finished && (
              <p>
                {t("net.check.done")} {finished}
              </p>
            )}
            <button
              className="link"
              onClick={() => go("diagnostics?history=1")}
            >
              {t("net.check.more")}
            </button>
          </div>
          <Button onClick={runAgain} disabled={!finished || busy}>
            <RotateCw className="size-3.5" />
            {t("net.check.retry")}
          </Button>
        </div>
      </div>
    </NetworkDrawer>
  );
}
