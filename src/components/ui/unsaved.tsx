import { useEffect } from "react";
import { useBlocker } from "react-router-dom";
import { useI18n } from "@/lib/i18n";
import { useUnsaved } from "@/store/unsaved";
import { Button } from "./controls";
import { Dialog } from "./overlays";

/// 有没保存的修改时，离开当前页、刷新、退出应用都先问一句。
/// 选中项放在网址参数里的页面，用 `params` 列出参数名，切到另一项时也问。
export function UnsavedGuard({
  dirty,
  params = [],
}: {
  dirty: boolean;
  params?: readonly string[];
}) {
  const { t } = useI18n();
  const blocker = useBlocker(({ currentLocation, nextLocation }) => {
    if (!dirty) return false;
    if (currentLocation.pathname !== nextLocation.pathname) return true;
    const from = new URLSearchParams(currentLocation.search);
    const to = new URLSearchParams(nextLocation.search);
    return params.some((name) => from.get(name) !== to.get(name));
  });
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
