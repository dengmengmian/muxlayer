import { useCallback, useSyncExternalStore } from "react";
import { fetchSourceIcons } from "./api";

// WebView-local. Cache misses too, so scrolling past an uninstalled app
// never causes a stream of native lookups.
const icons = new Map<string, string | null>();
const waiting = new Map<string, Set<() => void>>();
let loading = false;

function schedule() {
  if (loading || !waiting.size) return;
  loading = true;
  window.setTimeout(async () => {
    const names = Array.from(waiting.keys()).slice(0, 32);
    try {
      if (!names.length) return;
      const result = await fetchSourceIcons(names);
      for (const name of names) {
        const src = result[name];
        icons.set(name, typeof src === "string" ? src : null);
        if (icons.size > 96) icons.delete(icons.keys().next().value!);
      }
    } catch (error) {
      console.warn("Could not load clipboard application icons", error);
    } finally {
      for (const name of names) {
        const listeners = waiting.get(name);
        waiting.delete(name);
        listeners?.forEach((notify) => notify());
      }
      loading = false;
      schedule();
    }
  }, 60);
}

export function useSourceIcon(name: string | null, visible: boolean) {
  return useSyncExternalStore(
    useCallback(
      (notify) => {
        if (!visible || !name || icons.has(name)) return () => {};
        const listeners = waiting.get(name) ?? new Set<() => void>();
        listeners.add(notify);
        waiting.set(name, listeners);
        schedule();
        return () => {
          listeners.delete(notify);
          if (!listeners.size && waiting.get(name) === listeners)
            waiting.delete(name);
        };
      },
      [name, visible]
    ),
    () => (name ? icons.get(name) : null)
  );
}
