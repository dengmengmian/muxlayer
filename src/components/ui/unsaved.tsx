import { useEffect } from "react";
import { useBlocker } from "react-router-dom";
import { useI18n } from "@/lib/i18n";
import { useUnsaved } from "@/store/unsaved";
import { Button } from "./controls";
import { Dialog } from "./overlays";

/// 有没保存的修改时，离开当前页（含切到同页的另一项、刷新、退出应用）先问一句。
export function UnsavedGuard({ dirty }: { dirty: boolean }) {
  const { t } = useI18n();
  const blocker = useBlocker(
    ({ currentLocation, nextLocation }) =>
      dirty && currentLocation.pathname !== nextLocation.pathname
  );
  useEffect(() => {
    if (!dirty) return;
    const release = useUnsaved.getState().hold();
    const onUnload = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener("beforeunload", onUnload);
    return () => {
      release();
      window.removeEventListener("beforeunload", onUnload);
    };
  }, [dirty]);

  const stay = () => blocker.reset?.();
  return (
    <Dialog
      open={blocker.state === "blocked"}
      title={t("ui.discard_title")}
      onClose={stay}
      footer={
        <>
          <Button onClick={() => blocker.proceed?.()} kind="danger">
            {t("ui.discard")}
          </Button>
          <Button onClick={stay} kind="primary" data-autofocus>
            {t("ui.keep_editing")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("ui.discard_body")}</p>
    </Dialog>
  );
}
