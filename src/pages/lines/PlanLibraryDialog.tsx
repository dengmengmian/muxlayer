import { Button, Dialog, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { LineGroup } from "./model";
import { useLineText } from "./useLineText";

/// 方案库：按协议列出全部方案，选一个打开路径编辑器。
export function PlanLibraryDialog({
  groups,
  onPick,
  onClose,
}: {
  groups: LineGroup[];
  onPick: (protocol: string, planId: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  return (
    <Dialog
      open
      wide
      title={t("lines.library")}
      onClose={onClose}
      footer={<Button onClick={onClose}>{t("ui.close")}</Button>}
    >
      {groups.length === 0 && (
        <p className="text-text-secondary">{t("lines.library_empty")}</p>
      )}
      {groups.map((group) => (
        <section key={group.protocol} className="flex flex-col gap-1">
          <h3 className="font-semibold">{lineName(group.protocol)}</h3>
          <ul className="flex flex-col">
            {group.plans.map((plan) => (
              <li
                key={plan.profile.id}
                className="flex items-center border-t border-border"
              >
                <button
                  type="button"
                  onClick={() => onPick(group.protocol, plan.profile.id)}
                  className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-2 text-left hover:bg-hover"
                >
                  <span className="truncate font-medium">
                    {plan.profile.name}
                  </span>
                  {plan.is_effective && (
                    <Tag tone="live">{t("lines.plan_active")}</Tag>
                  )}
                  <span className="ml-auto flex-none text-xs text-text-secondary">
                    {t(`lines.mode.${plan.profile.mode}`)}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </Dialog>
  );
}
