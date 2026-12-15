import { useState, type ReactNode } from "react";
import { useI18n } from "@/lib/i18n";
import { Button } from "./controls";
import { Dialog } from "./overlays";

export interface ConfirmOptions {
  title: string;
  body: ReactNode;
  confirmLabel: string;
  danger?: boolean;
  /// 抛错时弹窗不关，并把原因显示出来。
  run: () => void | Promise<void>;
}

function messageOf(error: unknown): string {
  if (error && typeof error === "object" && "message" in error) {
    return String(error.message);
  }
  return String(error);
}

/// 确认弹窗。用法：const [ask, dialog] = useConfirm(); ask({...}); 再把 dialog 渲染出来。
export function useConfirm(): [(options: ConfirmOptions) => void, ReactNode] {
  const { t } = useI18n();
  const [options, setOptions] = useState<ConfirmOptions | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const close = () => {
    setOptions(null);
    setError(null);
  };
  const confirm = async () => {
    if (!options || busy) return;
    setBusy(true);
    setError(null);
    try {
      await options.run();
      close();
    } catch (reason) {
      setError(messageOf(reason));
    } finally {
      setBusy(false);
    }
  };

  const dialog = (
    <Dialog
      open={options !== null}
      title={options?.title ?? ""}
      onClose={close}
      locked={busy}
      footer={
        <>
          <Button onClick={close} disabled={busy} data-autofocus>
            {t("ui.cancel")}
          </Button>
          <Button
            kind={options?.danger ? "danger-solid" : "primary"}
            busy={busy}
            onClick={() => void confirm()}
          >
            {options?.confirmLabel}
          </Button>
        </>
      }
    >
      <div className="text-text-secondary">{options?.body}</div>
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
  return [setOptions, dialog];
}
