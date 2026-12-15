import type { LucideIcon } from "lucide-react";
import {
  ArrowLeftRight,
  Cloud,
  ListTree,
  MessageSquare,
  Puzzle,
  Waypoints,
} from "lucide-react";

export interface NavEntry {
  to: string;
  labelKey: string;
  icon: LucideIcon;
}

export const PRIMARY_NAV: readonly NavEntry[] = [
  { to: "/", labelKey: "shell.lines", icon: Waypoints },
  { to: "/providers", labelKey: "shell.providers", icon: Cloud },
  { to: "/requests", labelKey: "shell.requests", icon: ListTree },
  { to: "/sessions", labelKey: "shell.sessions", icon: MessageSquare },
  { to: "/agents", labelKey: "shell.agents", icon: ArrowLeftRight },
  { to: "/extensions", labelKey: "shell.extensions", icon: Puzzle },
];

export const EXTENSION_SECTIONS = ["mcp", "skills", "instructions"] as const;
export const SETTING_SECTIONS = [
  "general",
  "gateway",
  "security",
  "data",
  "diagnostics",
  "pet",
  "about",
] as const;

/// 旧地址 → 新地址。书签、桌宠菜单、托盘和外部深链都可能还在用旧地址。
export const LEGACY_ROUTES: Readonly<Record<string, string>> = {
  "/routes": "/",
  "/tools": "/?clients=1",
  "/gateway": "/settings/gateway",
  "/logs": "/requests",
  "/diagnostics": "/settings/diagnostics",
  "/instructions": "/extensions/instructions",
  "/mcp": "/extensions/mcp",
  "/skills": "/extensions/skills",
  "/agent-gateway": "/agents",
  "/pet-chat": "/settings/pet/chat",
  "/quick-setup": "/setup",
};

/// 合并目标地址自带的参数和旧链接带来的参数，旧链接的优先。
export function legacyTarget(target: string, search: string): string {
  const [path, own = ""] = target.split("?");
  const params = new URLSearchParams(own);
  new URLSearchParams(search).forEach((value, key) => params.set(key, value));
  const query = params.toString();
  return query ? `${path}?${query}` : path;
}

/// `/settings?tab=xxx` 是旧写法；不认识的值回到通用页。
export function settingsTabTarget(tab: string | null): string {
  const known = (SETTING_SECTIONS as readonly string[]).includes(tab ?? "");
  return `/settings/${known ? tab : "general"}`;
}
