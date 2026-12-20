import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { applyStoredTheme, watchSystemTheme } from "@/lib/theme";
import "../index.css";
import { PanelApp } from "./PanelApp";

applyStoredTheme();
watchSystemTheme();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <PanelApp nativeSlide={"__MUX_CLIPBOARD_SLIDE__" in window} />
  </StrictMode>
);
