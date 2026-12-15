import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, LoadFailed, Loading, Notice } from "@/components/ui";
import { useLineText } from "@/pages/lines/useLineText";
import { useI18n } from "@/lib/i18n";
import { useLines } from "@/store/lines";
import { useProviders } from "@/store/global";
import type {
  ProviderDeleteImpact,
  ProviderView,
  RouteDeleteImpact,
} from "@/lib/bindings";

const CONFLICT = "ROUTE_PROFILE_VERSION_CONFLICT";

export function DeleteProviderDialog({
  provider,
  onClose,
  onDeleted,
}: {
  provider: ProviderView;
  onClose: () => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const [impact, setImpact] = useState<ProviderDeleteImpact | null>(null);
  const [heirs, setHeirs] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [isDeleting, setDeleting] = useState(false);

  const load = useCallback(async () => {
    try {
      setImpact(await api.previewProviderDelete(provider.id));
      setError(null);
    } catch (reason) {
      setError((reason as api.AppError).message);
    }
  }, [provider.id]);
  useEffect(() => {
    void load();
  }, [load]);

  const waiting = (impact?.routes ?? []).filter(
    (route) => route.needs_replacement
  );
  const isReady =
    impact !== null && waiting.every((route) => heirs[route.profile_id]);

  const remove = async () => {
    setDeleting(true);
    setError(null);
    try {
      await api.deleteProvider(
        provider.id,
        waiting.map((route) => ({
          profile_id: route.profile_id,
          version: route.version,
          new_primary_id: heirs[route.profile_id],
        }))
      );
      onDeleted();
      void useProviders.getState().refetch();
      void useLines.getState().refresh();
    } catch (reason) {
      const { code, message } = reason as api.AppError;
      if (code === CONFLICT) {
        setHeirs({});
        await load();
      }
      setError(code === CONFLICT ? t("lines.conflict") : message);
      setDeleting(false);
    }
  };

  return (
    <Dialog
      open
      title={t("prov.delete_title", { name: provider.name })}
      onClose={onClose}
      locked={isDeleting}
      footer={
        <>
          <Button onClick={onClose} disabled={isDeleting} data-autofocus>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="danger-solid"
            busy={isDeleting}
            disabled={!isReady}
            onClick={() => void remove()}
          >
            {t("prov.delete")}
          </Button>
        </>
      }
    >
      {!impact && !error && <Loading className="px-0" />}
      {!impact && error && (
        <LoadFailed message={error} onRetry={() => void load()} />
      )}
      {impact && error && <Notice tone="bad">{error}</Notice>}
      {impact && (
        <>
          <p className="text-text-secondary">{t("prov.delete_body")}</p>
          {impact.is_global_fallback && (
            <Notice tone="warn">{t("prov.delete_fallback")}</Notice>
          )}
          {impact.routes.length === 0 && (
            <p className="text-text-secondary">{t("prov.delete_unused")}</p>
          )}
          <ul>
            {impact.routes.map((route) => (
              <RouteImpact
                key={route.profile_id}
                route={route}
                heir={heirs[route.profile_id] ?? ""}
                onPick={(id) => setHeirs({ ...heirs, [route.profile_id]: id })}
              />
            ))}
          </ul>
        </>
      )}
    </Dialog>
  );
}

function RouteImpact({
  route,
  heir,
  onPick,
}: {
  route: RouteDeleteImpact;
  heir: string;
  onPick: (id: string) => void;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const name = `${lineName(route.input_protocol)} · ${route.profile_name}`;
  return (
    <li className="flex flex-col gap-1.5 border-t border-border py-2.5">
      <div>
        <span className="font-semibold">{name}</span>
        {!route.in_effect && (
          <span className="text-text-muted"> {t("prov.plan_inactive")}</span>
        )}
      </div>
      {route.becomes_empty && (
        <p className={route.in_effect ? "text-error" : "text-text-secondary"}>
          {t("prov.delete_empties")}
        </p>
      )}
      {!route.becomes_empty && !route.needs_replacement && (
        <p className="text-text-secondary">{t("prov.delete_backup")}</p>
      )}
      {route.needs_replacement && (
        <label className="flex flex-wrap items-center gap-2">
          <span>{t("prov.delete_heir")}</span>
          <select
            className="form-input max-w-56"
            aria-label={t("prov.delete_heir_for", { name })}
            value={heir}
            onChange={(event) => onPick(event.target.value)}
          >
            <option value="" disabled>
              {t("prov.delete_pick")}
            </option>
            {route.remaining_members.map((member) => (
              <option key={member.provider_id} value={member.provider_id}>
                {member.provider_name}
              </option>
            ))}
          </select>
        </label>
      )}
    </li>
  );
}
