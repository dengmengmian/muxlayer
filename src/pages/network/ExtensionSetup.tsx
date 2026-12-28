import { useEffect, useEffectEvent, useState } from "react";
import { Button, Dialog } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { errorText, networkApi } from "@/lib/networkApi";
import type { TakeoverView } from "@/types/network";
import { notifyNetworkChanged } from "./shared";

const deferredKey = "muxlayer.smartProxy.deferred";

export function extensionAction(state: string) {
  switch (state) {
    case "not_installed":
      return "net.takeover.action.install_extension";
    case "outdated":
      return "net.takeover.action.update_extension";
    case "needs_approval":
      return "net.recovery.allow";
  }
}

export function extensionDeferred() {
  return localStorage.getItem(deferredKey) === "1";
}

export function StartupExtensionSetup() {
  const [view, setView] = useState<TakeoverView | null>(null);
  useEffect(() => {
    if (extensionDeferred()) return;
    let live = true;
    void networkApi
      .takeoverView()
      .then((next) => {
        if (
          live &&
          next.proxy_service.auto_connect &&
          next.configured_mode === "transparent" &&
          (next.active_mode === "none" || next.active_mode === "local_proxy") &&
          extensionAction(next.modes.transparent.state)
        ) {
          setView(next);
        }
      })
      .catch((error) =>
        console.warn("Extension startup check failed", errorText(error))
      );
    return () => {
      live = false;
    };
  }, []);
  return view && <ExtensionSetup view={view} onClose={() => setView(null)} />;
}

export function ExtensionSetup({
  view,
  onClose,
}: {
  view: TakeoverView;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [state, setState] = useState(view.modes.transparent.state);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const action = extensionAction(state);
  const waiting = state === "needs_approval";
  const apply = async () => {
    setBusy(true);
    setError("");
    try {
      const result = await networkApi.applyTakeoverMode("transparent", false);
      if (result.active_mode === "transparent") {
        localStorage.removeItem(deferredKey);
        onClose();
      } else {
        setError(t("net.home.disabled"));
      }
    } catch (reason) {
      const code = (reason as { code?: string })?.code;
      if (code === "transparent_approval_required") setState("needs_approval");
      else if (code === "transparent_reboot_required")
        setState("reboot_required");
      else setError(errorText(reason));
    } finally {
      setBusy(false);
      notifyNetworkChanged();
    }
  };
  // Only resume the user's current request, once, while this guide is open.
  const resume = useEffectEvent(async (next: TakeoverView) => {
    if (next.active_mode === "transparent") {
      localStorage.removeItem(deferredKey);
      onClose();
      return;
    }
    if (
      next.configured_mode !== view.configured_mode ||
      next.proxy_service.auto_connect !== view.proxy_service.auto_connect ||
      (next.active_mode !== view.active_mode &&
        !(view.active_mode === "none" && next.active_mode === "local_proxy"))
    ) {
      setError(t("net.extension.changed"));
      return;
    }
    await apply();
  });
  useEffect(() => {
    if (!waiting || busy || error) return;
    let cancelled = false;
    let checking = false;
    const check = async () => {
      if (cancelled || checking || document.hidden) return;
      checking = true;
      try {
        const next = await networkApi.takeoverView();
        if (cancelled || next.transitional) return;
        const card = next.modes.transparent;
        if (
          ["not_installed", "outdated", "reboot_required"].includes(card.state)
        ) {
          setState(card.state);
        } else if (
          next.active_mode === "transparent" ||
          (["ready", "service_stopped"].includes(card.state) &&
            card.available &&
            card.identity_state === "match")
        ) {
          cancelled = true;
          await resume(next);
        }
      } catch (reason) {
        if (!cancelled) setError(errorText(reason));
      } finally {
        checking = false;
      }
    };
    window.addEventListener("focus", check);
    const timer = window.setInterval(check, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", check);
    };
  }, [waiting, busy, error]);
  const allow = async () => {
    setBusy(true);
    setError("");
    try {
      await networkApi.openExtensionSettings();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  };
  const skip = () => {
    localStorage.setItem(deferredKey, "1");
    onClose();
  };
  return (
    <Dialog
      open
      title={t(
        waiting
          ? "net.recovery.pending"
          : (action ?? "net.takeover.state.reboot_required")
      )}
      locked={busy}
      onClose={skip}
      footer={
        <>
          <Button disabled={busy} onClick={skip} data-autofocus>
            {t("net.extension.skip")}
          </Button>
          {action && (
            <Button
              kind="primary"
              busy={busy}
              onClick={() => void (waiting ? allow() : apply())}
            >
              {t(action)}
            </Button>
          )}
        </>
      }
    >
      <p className="text-text-secondary">
        {t(
          waiting
            ? "net.extension.approve"
            : state === "outdated"
              ? "net.extension.update"
              : state === "reboot_required"
                ? "net.extension.restart"
                : "net.extension.install"
        )}
      </p>
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
