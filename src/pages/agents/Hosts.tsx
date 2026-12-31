import { useState } from "react";
import { RefreshCcw } from "lucide-react";
import * as api from "@/lib/api";
import { Button, Dot, Notice, useConfirm } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { HostIntegrationStatus } from "@/lib/bindings";
import { agentErrorText } from "./model";

type NoticeState = {
  tone: "ok" | "warn" | "bad";
  text: string;
  force?: boolean;
};

function hostStateKey(host: HostIntegrationStatus): string {
  if (host.integration_mode === "unsupported") return "unsupported";
  if (!host.installed) return "not_installed";
  if (
    host.verification_state === "broken" ||
    host.mcp_state === "conflict" ||
    host.skill_state === "modified"
  )
    return "attention";
  if (host.integration_mode === "cli_only") return "cli_only";
  if (host.verification_state === "verified") return "verified";
  if (host.verification_state === "configured") return "configured";
  if (host.verification_state === "reload_required") return "reload";
  if (host.verification_state === "partially_configured") return "partial";
  if (host.verification_state === "not_configured") return "not_connected";
  if (host.ready) return "configured";
  if (
    host.mcp_state === "configured" ||
    host.mcp_state === "stale" ||
    host.skill_state === "installed" ||
    host.skill_state === "update_available"
  )
    return "partial";
  return "not_connected";
}

function verificationLabel(
  state: string,
  t: ReturnType<typeof useI18n>["t"]
): string {
  if (!state) return "";
  return t(`agents.host.verify_state.${state}`);
}

function hostTone(
  host: HostIntegrationStatus
): "live" | "warn" | "bad" | "neutral" {
  switch (hostStateKey(host)) {
    case "verified":
      return "live";
    case "configured":
    case "reload":
    case "attention":
    case "partial":
      return "warn";
    case "unsupported":
      return "bad";
    default:
      return "neutral";
  }
}

function localizeWarning(
  warning: string,
  t: ReturnType<typeof useI18n>["t"]
): string {
  if (warning.includes("not managed")) return t("agents.host.warn.conflict");
  if (warning.includes("modified")) return t("agents.host.warn.modified");
  if (warning.includes("old executable")) return t("agents.host.warn.stale");
  return warning;
}

function setupLabelKey(host: HostIntegrationStatus): string {
  const needsRepair =
    host.mcp_state === "conflict" || host.skill_state === "modified";
  if (needsRepair) return "agents.host.repair";
  const hasConfiguredPart =
    host.mcp_state === "configured" ||
    host.mcp_state === "stale" ||
    host.skill_state === "installed" ||
    host.skill_state === "update_available";
  return hasConfiguredPart ? "agents.host.update" : "agents.host.setup";
}

export function HostIntegrations({
  hosts,
  onChanged,
}: {
  hosts: HostIntegrationStatus[];
  onChanged: () => void;
}) {
  const { t } = useI18n();
  const [ask, confirmDialog] = useConfirm();
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const [notices, setNotices] = useState<Record<string, NoticeState>>({});
  const setBusyFor = (id: string, value: boolean) =>
    setBusy((prev) => ({ ...prev, [id]: value }));
  const setNotice = (id: string, notice: NoticeState | null) =>
    setNotices((prev) => {
      const next = { ...prev };
      if (notice) next[id] = notice;
      else delete next[id];
      return next;
    });

  const setup = (host: HostIntegrationStatus, repair: boolean) => {
    const labelKey = setupLabelKey(host);
    ask({
      title: t(
        repair ? "agents.host.repair_title" : "agents.host.setup_title",
        {
          name: host.name,
        }
      ),
      body: t("agents.host.setup_body", { name: host.name }),
      confirmLabel: t(labelKey),
      run: () => {
        void (async () => {
          setBusyFor(host.host_id, true);
          setNotice(host.host_id, null);
          try {
            const outcome = await api.setupAgentGatewayHost(
              host.host_id,
              repair
            );
            const actionKey =
              outcome.action === "repaired"
                ? "agents.host.outcome.repaired"
                : outcome.action === "updated"
                  ? "agents.host.outcome.updated"
                  : "agents.host.outcome.configured";
            const base =
              outcome.action === "already_configured"
                ? t("agents.host.already", { name: host.name })
                : t(actionKey, {
                    name: host.name,
                    mcp: t(`agents.host.mcp.${outcome.mcp_state}`),
                    skill: t(`agents.host.skill.${outcome.skill_state}`),
                  });
            const verification = verificationLabel(
              outcome.verification_state,
              t
            );
            const verified = outcome.verification_state === "verified";
            const parts = [base];
            if (verification)
              parts.push(`${t("agents.host.verify_label")} ${verification}`);
            if (!verified && outcome.verification_detail) {
              parts.push(outcome.verification_detail);
            }
            if (outcome.warnings.length > 0) {
              parts.push(
                outcome.warnings
                  .map((warning) => localizeWarning(warning, t))
                  .join(" ")
              );
            }
            setNotice(host.host_id, {
              tone: outcome.warnings.length > 0 || !verified ? "warn" : "ok",
              text: parts.join(" "),
            });
          } catch (reason) {
            setNotice(host.host_id, {
              tone: "bad",
              text: agentErrorText(reason as api.AppError, t),
            });
          } finally {
            setBusyFor(host.host_id, false);
            onChanged();
          }
        })();
      },
    });
  };

  const remove = (host: HostIntegrationStatus, force: boolean) => {
    ask({
      title: t(
        force ? "agents.host.force_remove_title" : "agents.host.remove_title",
        { name: host.name }
      ),
      body: t(
        force ? "agents.host.force_remove_body" : "agents.host.remove_body",
        { name: host.name }
      ),
      confirmLabel: t(
        force ? "agents.host.force_remove" : "agents.host.remove"
      ),
      run: () => {
        void (async () => {
          setBusyFor(host.host_id, true);
          setNotice(host.host_id, null);
          try {
            const outcome = await api.removeAgentGatewayHost(
              host.host_id,
              force
            );
            const changed = outcome.mcp_changed || outcome.skill_changed;
            if (changed) {
              setNotice(host.host_id, {
                tone: outcome.warnings.length > 0 ? "warn" : "ok",
                text: t("agents.host.removed", { name: host.name }),
              });
            } else if (outcome.warnings.length > 0) {
              setNotice(host.host_id, {
                tone: "warn",
                text: t("agents.host.kept_user", { name: host.name }),
                force: true,
              });
            } else {
              setNotice(host.host_id, {
                tone: "ok",
                text: t("agents.host.already_removed", { name: host.name }),
              });
            }
          } catch (reason) {
            setNotice(host.host_id, {
              tone: "bad",
              text: agentErrorText(reason as api.AppError, t),
            });
          } finally {
            setBusyFor(host.host_id, false);
            onChanged();
          }
        })();
      },
    });
  };

  const verify = (host: HostIntegrationStatus) => {
    void (async () => {
      setBusyFor(host.host_id, true);
      setNotice(host.host_id, null);
      try {
        const result = await api.verifyAgentGatewayHost(host.host_id);
        setNotice(host.host_id, {
          tone: result.ok ? "ok" : "warn",
          text: result.ok
            ? t("agents.host.verify_ok", { name: host.name })
            : `${t("agents.host.verify_failed", { name: host.name })} ${result.details.join(" ")}`,
        });
      } catch (reason) {
        setNotice(host.host_id, {
          tone: "bad",
          text: agentErrorText(reason as api.AppError, t),
        });
      } finally {
        setBusyFor(host.host_id, false);
        onChanged();
      }
    })();
  };

  return (
    <div role="region" aria-label={t("agents.host.title")}>
      <div className="flex flex-wrap items-center gap-2 pb-2 pt-6">
        <h2 className="min-w-0 flex-1 text-base font-semibold tracking-[-0.02em]">
          {t("agents.host.title")}
        </h2>
        <span className="text-xs text-text-muted">
          {t("agents.host.subtitle")}
        </span>
      </div>
      <div className="rounded-lg shadow-hairline">
        {hosts.length === 0 && (
          <p className="px-4 py-3 text-text-secondary">
            {t("agents.host.none")}
          </p>
        )}
        {hosts.map((host) => {
          const isBusy = busy[host.host_id] === true;
          const notice = notices[host.host_id];
          const stateKey = hostStateKey(host);
          const needsRepair =
            host.mcp_state === "conflict" || host.skill_state === "modified";
          const labelKey = setupLabelKey(host);
          const hasManaged =
            host.mcp_state === "configured" ||
            host.mcp_state === "stale" ||
            host.skill_state === "installed" ||
            host.skill_state === "update_available" ||
            host.skill_state === "modified";
          return (
            <div
              key={host.host_id}
              role="group"
              aria-label={host.name}
              className="border-b border-border px-4 last:border-0 hover:bg-hover"
            >
              <div className="flex min-h-[56px] flex-wrap items-center gap-x-3 gap-y-2 py-3">
                <div className="min-w-0 flex-1">
                  <span className="block text-base font-semibold leading-tight tracking-[-0.02em]">
                    {host.name}
                  </span>
                  <span className="mt-0.5 block font-mono text-xs leading-relaxed text-text-secondary [overflow-wrap:anywhere]">
                    {host.installed
                      ? (host.version ?? host.executable ?? "—")
                      : t("agents.host.not_installed")}
                    {" · "}
                    {t(`agents.host.mode.${host.integration_mode}`)}
                    {" · "}
                    {t("agents.host.mcp_label")}{" "}
                    {t(`agents.host.mcp.${host.mcp_state}`)}
                    {" · "}
                    {t("agents.host.skill_label")}{" "}
                    {t(`agents.host.skill.${host.skill_state}`)}
                    {host.verification_state && (
                      <>
                        {" · "}
                        {t("agents.host.verify_label")}{" "}
                        {verificationLabel(host.verification_state, t)}
                      </>
                    )}
                  </span>
                </div>
                <span className="flex flex-none items-center gap-1.5 text-xs font-medium">
                  <Dot tone={hostTone(host)} />
                  {t(`agents.host.state.${stateKey}`)}
                </span>
                <div className="flex flex-none flex-wrap items-center justify-end gap-2">
                  {host.can_setup &&
                    (!host.ready ||
                      (host.verification_state !== "verified" &&
                        host.verification_state !== "")) && (
                      <Button
                        kind={needsRepair ? "primary" : undefined}
                        busy={isBusy}
                        onClick={() => setup(host, needsRepair)}
                      >
                        {t(labelKey)}
                      </Button>
                    )}
                  {(host.can_setup || hasManaged) && (
                    <Button busy={isBusy} onClick={() => verify(host)}>
                      <RefreshCcw aria-hidden className="h-3.5 w-3.5" />
                      {t("agents.host.verify")}
                    </Button>
                  )}
                  {(hasManaged || host.mcp_state === "conflict") &&
                    host.integration_mode !== "unsupported" && (
                      <Button busy={isBusy} onClick={() => remove(host, false)}>
                        {t("agents.host.remove")}
                      </Button>
                    )}
                </div>
              </div>
              {(notice || host.warnings.length > 0 || host.error) && (
                <div className="pb-3">
                  {notice && (
                    <Notice
                      tone={
                        notice.tone === "ok"
                          ? "live"
                          : notice.tone === "warn"
                            ? "warn"
                            : "bad"
                      }
                      action={
                        notice.force ? (
                          <Button
                            kind="danger"
                            busy={isBusy}
                            onClick={() => remove(host, true)}
                          >
                            {t("agents.host.force_remove")}
                          </Button>
                        ) : undefined
                      }
                    >
                      {notice.text}
                    </Notice>
                  )}
                  {!notice && host.warnings.length > 0 && (
                    <p className="text-xs text-text-secondary [overflow-wrap:anywhere]">
                      {host.warnings
                        .map((warning) => localizeWarning(warning, t))
                        .join(" ")}
                    </p>
                  )}
                  {!notice && host.error && (
                    <p className="text-xs text-text-secondary [overflow-wrap:anywhere]">
                      {host.error}
                    </p>
                  )}
                  {!notice &&
                    !host.error &&
                    host.verification_state &&
                    host.verification_state !== "verified" &&
                    host.verification_detail && (
                      <p className="text-xs text-text-secondary [overflow-wrap:anywhere]">
                        {host.verification_detail}
                      </p>
                    )}
                </div>
              )}
            </div>
          );
        })}
      </div>
      {confirmDialog}
    </div>
  );
}
