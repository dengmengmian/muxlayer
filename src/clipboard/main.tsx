import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { applyStoredTheme, watchSystemTheme } from "@/lib/theme";
import "../index.css";
import { PanelApp } from "./PanelApp";

applyStoredTheme();
watchSystemTheme();

// Native sliding only runs when the panel is created, never on an idle reload.
const navigation = performance.getEntriesByType("navigation")[0] as
  | PerformanceNavigationTiming
  | undefined;
const nativeSlide =
  "__MUX_CLIPBOARD_SLIDE__" in window && navigation?.type !== "reload";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <PanelApp nativeSlide={nativeSlide} />
  </StrictMode>
);
