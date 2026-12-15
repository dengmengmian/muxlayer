import { useState, type ReactNode } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Notice, useConfirm } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useLines } from "@/store/lines";
import type { LineMember, LineStatus, ProviderView } from "@/lib/bindings";
import type { RoutingConditions } from "@/types/route-profile";
import { parseConditions } from "./model";
import { ConditionsDialog } from "./ConditionsDialog";
import { useLineText } from "./useLineText";

const VERSION_CONFLICT = "ROUTE_PROFILE_VERSION_CONFLICT";

/// 刚重读过的同一条线路；已经不在了就用原来的。
export function latestLine(line: LineStatus): LineStatus {
  const lines = useLines.getState().value?.lines ?? [];
  return lines.find((item) => item.profile.id === line.profile.id) ?? line;
}

export interface LineActions {
  providers: ProviderView[];
  busy: boolean;
  /// 执行一次带版本检查的改动；成功后刷新并提示。
  change: (work: () => Promise<unknown>, message?: string) => Promise<boolean>;
  setPreferred: (line: LineStatus, member: LineMember) => Promise<void>;
  addMember: (line: LineStatus, providerId: string) => Promise<void>;
  removeMember: (line: LineStatus, member: LineMember) => void;
  move: (line: LineStatus, index: number, step: 1 | -1) => Promise<void>;
  editConditions: (line: LineStatus, member: LineMember) => void;
  restoreNow: (member: LineMember) => Promise<void>;
}

/// 线路的全部改动都从这里走：带上读到的版本，别处先改过就拒绝并重新读取。
/// `affectedBy` 给出会受影响的工具名，写进确认框。
export function useLineActions(
  providers: ProviderView[],
  affectedBy: (line: LineStatus) => string[]
): [LineActions, ReactNode] {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const refresh = useLines((s) => s.refresh);
  const [confirm, confirmDialog] = useConfirm();
  const [busy, setBusy] = useState(false);
  const [conditionsFor, setConditionsFor] = useState<{
    line: LineStatus;
    member: LineMember;
  } | null>(null);

  const explain = (reason: unknown): string => {
    const error = reason as api.AppError;
    return error.code === VERSION_CONFLICT
      ? t("lines.conflict")
      : error.message;
  };
  // 确认框里的执行：错误留在框内显示，不关框。
  const runInDialog = async (work: () => Promise<unknown>) => {
    try {
      await work();
      toast("success", t("lines.saved"));
    } catch (reason) {
      throw { ...(reason as api.AppError), message: explain(reason) };
    } finally {
      await refresh();
    }
  };
  const change: LineActions["change"] = async (work, message) => {
    if (busy) return false;
    setBusy(true);
    try {
      await work();
      toast("success", message ?? t("lines.saved"));
      return true;
    } catch (reason) {
      toast("error", explain(reason));
      return false;
    } finally {
      await refresh();
      setBusy(false);
    }
  };
  const affected = (line: LineStatus) => {
    const names = line.is_effective ? affectedBy(line) : [];
    return (
      <p>
        {names.length > 0
          ? t("lines.affected", { names: names.join("、") })
          : t("lines.affected_none")}
      </p>
    );
  };

  const actions: LineActions = {
    providers,
    busy,
    change,
    setPreferred: async (line, member) => {
      let preview;
      try {
        [preview] = await api.previewRoutePrimaryChange(member.provider_id, [
          line.profile.id,
        ]);
      } catch (reason) {
        toast("error", explain(reason));
        return;
      }
      if (!preview) return;
      confirm({
        title: t("lines.primary_title", { name: preview.to_provider_name }),
        body: (
          <div className="flex flex-col gap-2">
            <p>
              {t("lines.primary_body", {
                line: lineName(line.profile.input_protocol),
                from: preview.from_provider_name ?? t("lines.nobody"),
                to: preview.to_provider_name,
              })}
            </p>
            {preview.clears_conditions && <p>{t("lines.primary_clears")}</p>}
            {affected(line)}
            {preview.to_availability !== "verified" && (
              <Notice tone="warn">
                {t("lines.primary_unverified", {
                  name: preview.to_provider_name,
                })}
              </Notice>
            )}
          </div>
        ),
        confirmLabel: t("lines.set_preferred"),
        run: () =>
          runInDialog(() =>
            api.applyRoutePrimaryChange(member.provider_id, [
              { profile_id: preview.profile_id, version: preview.version },
            ])
          ),
      });
    },
    addMember: async (line, providerId) => {
      await change(() =>
        api.addProviderToRoute(
          line.profile.id,
          providerId,
          {},
          line.profile.version
        )
      );
    },
    removeMember: (line, member) => {
      const isLast = line.members.length === 1;
      const next = line.members.find(
        (m) => m.provider_id !== member.provider_id && !m.routing_conditions
      );
      const isPreferred = member.provider_id === line.preferred_provider_id;
      confirm({
        title: t("lines.remove_title", {
          line: lineName(line.profile.input_protocol),
          name: member.provider_name,
        }),
        body: (
          <div className="flex flex-col gap-2">
            {isLast && <p>{t("lines.remove_last")}</p>}
            {!isLast && isPreferred && next && (
              <p>{t("lines.remove_preferred", { next: next.provider_name })}</p>
            )}
            {affected(line)}
          </div>
        ),
        confirmLabel: t("lines.remove"),
        danger: true,
        run: () =>
          runInDialog(() =>
            api.removeProviderFromRoute(
              line.profile.id,
              member.provider_id,
              line.profile.version
            )
          ),
      });
    },
    move: async (line, index, step) => {
      const ids = line.members.map((m) => m.provider_id);
      const target = index + step;
      const order = ids.map((id, i) =>
        i === index ? ids[target] : i === target ? ids[index] : id
      );
      await change(() =>
        api.reorderRouteProviders(line.profile.id, order, line.profile.version)
      );
    },
    editConditions: (line, member) => setConditionsFor({ line, member }),
    restoreNow: async (member) => {
      await change(() => api.resetProviderRuntimeStatus(member.provider_id));
    },
  };

  const saveConditions = async (next: RoutingConditions) => {
    if (!conditionsFor) return;
    const { line, member } = conditionsFor;
    const raw = Object.keys(next).length > 0 ? JSON.stringify(next) : null;
    const isSaved = await change(() =>
      api.updateRouteProviderConditions(
        line.profile.id,
        member.provider_id,
        raw,
        line.profile.version
      )
    );
    if (isSaved) return setConditionsFor(null);
    // 没存上时列表已经重读过，带上新版本，用户再点一次就能存，不用关掉重填。
    setConditionsFor({ line: latestLine(line), member });
  };

  return [
    actions,
    <>
      {confirmDialog}
      {conditionsFor && (
        <ConditionsDialog
          target={{
            providerName: conditionsFor.member.provider_name,
            current:
              parseConditions(conditionsFor.member.routing_conditions) ?? {},
          }}
          busy={busy}
          onSave={(next) => void saveConditions(next)}
          onClose={() => setConditionsFor(null)}
        />
      )}
    </>,
  ];
}
