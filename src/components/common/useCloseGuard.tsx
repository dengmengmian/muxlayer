import type { ReactNode } from "react";
import { UnsavedGuard, useConfirm } from "@/components/ui";
import { useI18n } from "@/lib/i18n";

/// 弹窗里的表单：有没保存的修改时，关弹窗、换页、退出都先问一句。
export function useCloseGuard(
  isDirty: boolean,
  onClose: () => void
): [close: () => void, guard: ReactNode] {
  const { t } = useI18n();
  const [ask, dialog] = useConfirm();
  const close = () => {
    if (!isDirty) return onClose();
    ask({
      title: t("ui.discard_title"),
      body: t("ui.discard_body"),
      confirmLabel: t("ui.discard"),
      danger: true,
      run: onClose,
    });
  };
  return [
    close,
    <>
      <UnsavedGuard dirty={isDirty} />
      {dialog}
    </>,
  ];
}
