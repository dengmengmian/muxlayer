import { LogicalSize } from "@tauri-apps/api/dpi";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect } from "react";

/**
 * Remember a native window's logical size. Tauri labels for terminal/file
 * windows are unique per open, so the storage key is per window kind.
 */
export function useWindowSizeMemory(key: string) {
  useEffect(() => {
    const win = getCurrentWindow();
    const saved = localStorage.getItem(key);
    if (saved) {
      try {
        const size = JSON.parse(saved) as { width?: number; height?: number };
        if (size.width && size.height) {
          void win.setSize(new LogicalSize(size.width, size.height)).catch(() => undefined);
        }
      } catch {
        localStorage.removeItem(key);
      }
    }
    let timer = 0;
    const unlisten = win.onResized(() => {
      globalThis.clearTimeout(timer);
      timer = globalThis.setTimeout(() => {
        void (async () => {
          try {
            const [size, scale] = await Promise.all([win.innerSize(), win.scaleFactor()]);
            localStorage.setItem(
              key,
              JSON.stringify({
                width: Math.round(size.width / scale),
                height: Math.round(size.height / scale),
              }),
            );
          } catch {
            // Window may be closing; size memory is best effort.
          }
        })();
      }, 400);
    });
    return () => {
      globalThis.clearTimeout(timer);
      void unlisten.then((stop) => stop());
    };
  }, [key]);
}
