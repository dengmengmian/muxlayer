import { useState } from "react";
import { Button, Dialog } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useGatewayControl } from "@/store/gatewayControl";
import { activeRequestCount, useLines } from "@/store/lines";
import type { AppError } from "@/lib/api";

/// 停止和重启网关的确认。挂在常驻侧栏里，从哪里发起都是这一个。
export function GatewayConfirm() {
  const confirming = useGatewayControl((s) => s.confirming);
  return confirming && <ConfirmBody key={confirming} action={confirming} />;
}

function ConfirmBody({ action }: { action: "stop" | "restart" }) {
  const { t } = useI18n();
  const { stop, restart, dismiss } = useGatewayControl();
  const active = activeRequestCount(useLines((s) => s.value));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const confirm = async () => {
    setBusy(true);
    setError(null);
    try {
      await (action === "stop" ? stop() : restart());
      dismiss();
    } catch (reason) {
      setError((reason as AppError).message);
      setBusy(false);
    }
  };
  return (
    <Dialog
      open
      title={t(`gw.${action}_title`)}
      onClose={dismiss}
      locked={busy}
      footer={
        <>
          <Button onClick={dismiss} disabled={busy} data-autofocus>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="danger-solid"
            busy={busy}
            onClick={() => void confirm()}
          >
            {t(`gw.${action}`)}
          </Button>
        </>
      }
    >
      <div className="text-text-secondary">
        {action === "stop" && <p>{t("gw.stop_body")}</p>}
        {active ? <p>{t("gw.active_warning", { n: active })}</p> : null}
        {active === null && <p>{t("gw.active_unknown")}</p>}
      </div>
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
