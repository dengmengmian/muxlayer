import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog } from "@/components/ui";
import { events } from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";
import { useUnsaved } from "@/store/unsaved";

/// 从菜单或托盘退出时，有没保存的修改先问。有没有改动由前端实时告诉后端，
/// 没有改动时后端直接退出，不用等界面回应。
export function QuitDialog() {
  const { t } = useI18n();
  const hasUnsaved = useUnsaved((s) => s.count > 0);
  const [isAsking, setAsking] = useState(false);

  useEffect(() => {
    api
      .setUnsavedChanges(hasUnsaved)
      .catch((error: unknown) =>
        console.error("[quit] sync unsaved changes failed:", error)
      );
  }, [hasUnsaved]);
  useEffect(() => {
    const listener = events.quitRequested.listen(() => setAsking(true));
    return () => void listener.then((stop) => stop());
  }, []);

  const act = (command: () => Promise<unknown>) =>
    command().catch((error: api.AppError) => toast("error", error.message));
  const stay = () => {
    setAsking(false);
    void act(api.cancelQuit);
  };
  return (
    <Dialog
      open={isAsking}
      title={t("quit.title")}
      onClose={stay}
      footer={
        <>
          <Button kind="danger" onClick={() => void act(api.confirmQuit)}>
            {t("quit.run")}
          </Button>
          <Button kind="primary" onClick={stay} data-autofocus>
            {t("quit.stay")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("quit.body")}</p>
    </Dialog>
  );
}
