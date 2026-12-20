import { getCurrentWindow } from "@tauri-apps/api/window";
import { commands } from "@/lib/bindings";

async function panelState() {
  const result = await commands.clipboardPanelState();
  if (result.status === "error") throw result.error;
  return result.data;
}

export function panelWindow(platform = navigator.platform) {
  const host = getCurrentWindow();
  if (!platform.startsWith("Mac")) return host;

  // On macOS the WebView host stays hidden while its NSPanel is on screen.
  return {
    onFocusChanged: host.onFocusChanged.bind(host),
    isVisible: async () => (await panelState()).visible,
    isFocused: async () => (await panelState()).focused,
    hide: async () => {
      const result = await commands.clipboardHidePanel();
      if (result.status === "error") throw result.error;
    },
  };
}
