import React, { Suspense, lazy } from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { App } from "./app/App";
import { applyStoredTheme, watchSystemTheme } from "./lib/theme";
import "./index.css";

// 宠物窗口和主窗口共用一个 bundle、按 window label 分流——懒加载让
// 主窗口不用解析 PetApp 代码，宠物窗口也只多加载自己那个小 chunk。
const PetApp = lazy(() =>
  import("./pet/PetApp").then((m) => ({ default: m.PetApp }))
);

const ClipboardPanelApp = __CLIPBOARD_HISTORY_ENABLED__
  ? lazy(() =>
      import("./clipboard/PanelApp").then((m) => ({ default: m.PanelApp }))
    )
  : null;
const ClipboardSettingsApp = __CLIPBOARD_HISTORY_ENABLED__
  ? lazy(() =>
      import("./clipboard/SettingsApp").then((m) => ({
        default: m.SettingsApp,
      }))
    )
  : null;

// Keep one brand palette with system-like light/dark appearance. Older named
// palettes are migrated once so stale storage cannot resurrect retired colors.
applyStoredTheme();
watchSystemTheme();

const label = getCurrentWindow().label;
// Apply before the lazy panel chunk loads to avoid a white frame on cold opens.
if (__CLIPBOARD_HISTORY_ENABLED__ && label === "clipboard") {
  document.documentElement.classList.add("clipboard-panel-window");
}

function Root() {
  if (label === "pet") {
    return (
      <Suspense fallback={null}>
        <PetApp />
      </Suspense>
    );
  }
  if (label === "clipboard" && ClipboardPanelApp) {
    return (
      <Suspense fallback={null}>
        <ClipboardPanelApp />
      </Suspense>
    );
  }
  if (label === "clipboard-settings" && ClipboardSettingsApp) {
    return (
      <Suspense fallback={null}>
        <ClipboardSettingsApp />
      </Suspense>
    );
  }
  return <App />;
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Root />
  </React.StrictMode>
);
