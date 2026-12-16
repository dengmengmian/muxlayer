import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { Button, Dot, TONE_TEXT, Tag } from "@/components/ui";
import { memberViews } from "@/pages/lines/model";
import { useLineText } from "@/pages/lines/useLineText";
import { useI18n } from "@/lib/i18n";
import { useClock } from "@/lib/useClock";
import { cn } from "@/lib/utils";
import { useLines } from "@/store/lines";
import type { ProviderView } from "@/lib/bindings";
import { ProviderSection } from "./DetailSection";
import { PreferredDialog } from "./PreferredDialog";

export function LinesSection({ provider }: { provider: ProviderView }) {
  const now = useClock();
  const { t } = useI18n();
  const navigate = useNavigate();
  const { lineName, member: describe } = useLineText();
  const { value: overview, error } = useLines();
  const [isPicking, setPicking] = useState(false);
  const rows = (overview?.lines ?? []).flatMap((line) => {
    const view = memberViews(line).find(
      ({ member }) => member.provider_id === provider.id
    );
    return view ? [{ line, view }] : [];
  });
  return (
    <ProviderSection
      title={t("prov.lines")}
      action={
        <Button
          disabled={!provider.enabled}
          title={provider.enabled ? undefined : t("prov.preferred_disabled")}
          onClick={() => setPicking(true)}
        >
          {t("prov.set_preferred")}
        </Button>
      }
    >
      {!overview && (
        <p className={error ? "text-error" : "text-text-muted"}>
          {error ?? t("ui.loading")}
        </p>
      )}
      {overview && rows.length === 0 && (
        <p className="text-text-secondary">{t("prov.lines_none")}</p>
      )}
      <ul>
        {rows.map(({ line, view }) => (
          <li
            key={line.profile.id}
            className="flex min-h-12 min-w-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-border py-2.5"
          >
            <button
              type="button"
              className="link flex-none"
              onClick={() =>
                navigate(
                  `/?line=${line.profile.input_protocol}&plan=${line.profile.id}`
                )
              }
            >
              {lineName(line.profile.input_protocol)}
            </button>
            <span className="min-w-0 flex-1 truncate text-text-secondary">
              {line.profile.name}
            </span>
            {!line.is_effective && <Tag>{t("prov.plan_inactive")}</Tag>}
            <span
              className={cn(
                "ml-auto flex items-center gap-2 text-xs",
                TONE_TEXT[view.tone]
              )}
            >
              <Dot tone={view.tone} />
              {describe(view, line, now)}
            </span>
          </li>
        ))}
      </ul>
      {provider.is_active && (
        <p className="pt-2 text-xs text-text-secondary">
          {t("prov.is_fallback")}
        </p>
      )}
      {isPicking && (
        <PreferredDialog
          provider={provider}
          onClose={() => setPicking(false)}
        />
      )}
    </ProviderSection>
  );
}
