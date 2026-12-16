import type { LucideIcon } from "lucide-react";
import {
  Bot,
  ChartSpline,
  Cpu,
  Layers,
  MessagesSquare,
  Monitor,
  Puzzle,
  Radio,
  Route,
  ScrollText,
} from "lucide-react";

export interface NavEntry {
  to: string;
  labelKey: string;
  icon: LucideIcon;
}

export interface NavGroup {
  labelKey: string;
  entries: readonly NavEntry[];
}

export const NAV_GROUPS: readonly NavGroup[] = [
  {
    labelKey: "shell.group.access",
    entries: [
      { to: "/", labelKey: "shell.lines", icon: Route },
      { to: "/providers", labelKey: "shell.providers", icon: Layers },
      { to: "/clients", labelKey: "shell.clients", icon: Monitor },
      { to: "/extensions", labelKey: "shell.extensions", icon: Puzzle },
    ],
  },
  {
    labelKey: "shell.group.agent",
    entries: [
      { to: "/agents", labelKey: "shell.agents", icon: Bot },
      { to: "/sessions", labelKey: "shell.sessions", icon: MessagesSquare },
    ],
  },
  {
    labelKey: "shell.group.analysis",
    entries: [
      { to: "/requests", labelKey: "shell.requests", icon: ScrollText },
      { to: "/usage", labelKey: "shell.usage", icon: ChartSpline },
    ],
  },
];

export const PRIMARY_NAV: readonly NavEntry[] = NAV_GROUPS.flatMap(
  (group) => group.entries
);

/// 侧栏底部的两个常驻服务入口。
export const ENGINE_NAV = {
  gateway: { to: "/gateway", labelKey: "gw.engine", icon: Radio },
  service: { to: "/service", labelKey: "shell.service", icon: Cpu },
} as const;

export const EXTENSION_SECTIONS = ["mcp", "skills", "instructions"] as const;
export const SETTING_SECTIONS = [
  "general",
  "rules",
  "security",
  "data",
  "pet",
  "about",
] as const;

/// 旧地址 → 新地址。书签、桌宠菜单、托盘和外部深链都可能还在用旧地址。
export const LEGACY_ROUTES: Readonly<Record<string, string>> = {
  "/routes": "/",
  "/tools": "/clients",
  "/logs": "/requests",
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
