import { useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, Notice, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { tileInitial, tileTone } from "@/lib/tiles";
import { useProviders } from "@/store/global";
import { useLines } from "@/store/lines";
import type { ProviderView } from "@/lib/bindings";

/// 全局默认供应商：换掉后，没有自己首选方案的线路会用它。
export function GlobalSwitchDialog({
  providers,
  onClose,
  onChanged,
}: {
  providers: ProviderView[];
  onClose: () => void;
  onChanged: () => Promise<void>;
}) {
  const { t } = useI18n();
  const [picked, setPicked] = useState(
    () => providers.find((item) => item.is_active)?.id ?? ""
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const chosen = providers.find((item) => item.id === picked) ?? null;
  const save = async () => {
    if (!chosen || busy) return;
    setBusy(true);
    setError(null);
    try {
      await api.setActiveProvider(chosen.id);
      await onChanged();
      void useProviders.getState().refetch();
      await useLines.getState().refresh();
      onClose();
    } catch (reason) {
      setError((reason as api.AppError).message);
      setBusy(false);
    }
  };
  return (
    <Dialog
      open
      title={t("lines.global_pick")}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={busy}
            disabled={!chosen || chosen.is_active}
            onClick={() => void save()}
          >
            {t("prov.fallback")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("prov.fallback_body")}</p>
      {error && <Notice tone="bad">{error}</Notice>}
      <ul className="flex flex-col">
        {providers.map((provider) => (
          <li key={provider.id}>
            <label
              className={cn(
                "flex cursor-pointer items-center gap-3 rounded-md px-2 py-2 hover:bg-hover",
                !provider.enabled && "opacity-55"
              )}
            >
              <input
                type="radio"
                name="global-provider"
                checked={picked === provider.id}
                disabled={!provider.enabled || busy}
                onChange={() => setPicked(provider.id)}
              />
              <span
                aria-hidden="true"
                className={cn(
                  "tile tile-sm",
                  `tone-${tileTone(provider.name)}`
                )}
              >
                {tileInitial(provider.name)}
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate font-medium">
                  {provider.name}
                </span>
                <span className="block truncate text-xs text-text-secondary">
                  {provider.default_model}
                </span>
              </span>
              {provider.is_active && (
                <Tag tone="live">{t("lines.plan_active")}</Tag>
              )}
            </label>
          </li>
        ))}
      </ul>
    </Dialog>
  );
}
