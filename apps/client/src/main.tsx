import { getCurrentWindow } from "@tauri-apps/api/window";
import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { FilesWindow } from "./FilesWindow";
import { TerminalWindow } from "./TerminalWindow";
import "./styles.css";

function currentLabel(): string {
  try {
    return getCurrentWindow().label;
  } catch {
    return "main";
  }
}

function Root() {
  const label = currentLabel();
  if (label.startsWith("terminal-")) return <TerminalWindow />;
  if (label.startsWith("files-")) return <FilesWindow />;
  return <App />;
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Root />
  </React.StrictMode>,
);
