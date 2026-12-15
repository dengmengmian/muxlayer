import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, LoadFailed, Loading, Notice } from "@/components/ui";
import { useLineText } from "@/pages/lines/useLineText";
import { useI18n } from "@/lib/i18n";
import { useLines } from "@/store/lines";
import type { ProviderView, RoutePrimaryChange } from "@/lib/bindings";

const CONFLICT = "ROUTE_PROFILE_VERSION_CONFLICT";

/// 先看清每条线路会怎么变，再勾选要改的。默认一条都不选。
export function PreferredDialog({
  provider,
  onClose,
}: {
  provider: ProviderView;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const [changes, setChanges] = useState<RoutePrimaryChange[] | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);

  const load = useCallback(async () => {
    try {
      setChanges(await api.previewRoutePrimaryChange(provider.id));
      setError(null);
    } catch (reason) {
      setError((reason as api.AppError).message);
    }
  }, [provider.id]);
  useEffect(() => {
    void load();
  }, [load]);

  const targets = (changes ?? []).filter((change) =>
    picked.includes(change.profile_id)
  );
  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await api.applyRoutePrimaryChange(
        provider.id,
        targets.map(({ profile_id, version }) => ({ profile_id, version }))
      );
      void useLines.getState().refresh();
      onClose();
    } catch (reason) {
      const { code, message } = reason as api.AppError;
      if (code === CONFLICT) {
        setPicked([]);
        await load();
      }
      setError(code === CONFLICT ? t("lines.conflict") : message);
      setSaving(false);
    }
  };

  return (
    <Dialog
      open
      wide
      title={t("prov.preferred_title", { name: provider.name })}
      onClose={onClose}
      locked={isSaving}
      footer={
        <>
          <Button onClick={onClose} disabled={isSaving}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={isSaving}
            disabled={targets.length === 0}
            onClick={() => void save()}
          >
            {t("prov.preferred_apply", { n: targets.length })}
          </Button>
        </>
      }
    >
      {!changes && !error && <Loading className="px-0" />}
      {!changes && error && (
        <LoadFailed message={error} onRetry={() => void load()} />
      )}
      {changes && error && <Notice tone="bad">{error}</Notice>}
      {changes && (
        <p className="text-text-secondary">{t("prov.preferred_note")}</p>
      )}
      {changes && provider.availability !== "verified" && (
        <Notice tone="warn">
          {t("lines.primary_unverified", { name: provider.name })}
        </Notice>
      )}
      <ul>
        {changes?.map((change) => (
          <li key={change.profile_id} className="border-t border-border py-2">
            <label className="flex items-start gap-2.5">
              <input
                type="checkbox"
                className="mt-1"
                checked={picked.includes(change.profile_id)}
                disabled={!change.changed || change.blocked_code !== null}
                onChange={(event) =>
                  setPicked(
                    event.target.checked
                      ? [...picked, change.profile_id]
                      : picked.filter((id) => id !== change.profile_id)
                  )
                }
              />
              <span className="min-w-0">
                <span className="font-semibold">
                  {lineName(change.input_protocol)}
                </span>{" "}
                <span className="text-text-secondary">
                  {change.profile_name}
                  {!change.in_effect && ` · ${t("prov.plan_inactive")}`}
                </span>
                <ChangeNote change={change} />
              </span>
            </label>
          </li>
        ))}
      </ul>
    </Dialog>
  );
}

function ChangeNote({ change }: { change: RoutePrimaryChange }) {
  const { t } = useI18n();
  if (change.blocked_code) {
    return (
      <span className="block text-xs text-text-muted">
        {t(
          `prov.blocked.${change.blocked_code}`,
          t("prov.blocked.other", { code: change.blocked_code })
        )}
      </span>
    );
  }
  if (!change.changed) {
    return (
      <span className="block text-xs text-text-muted">
        {t("prov.preferred_already")}
      </span>
    );
  }
  return (
    <span className="block text-xs text-text-secondary">
      {t("prov.preferred_change", {
        from: change.from_provider_name ?? t("lines.nobody"),
        to: change.to_provider_name,
      })}
      {change.joins_route && ` ${t("prov.preferred_joins")}`}
      {change.clears_conditions && ` ${t("lines.primary_clears")}`}
    </span>
  );
}
