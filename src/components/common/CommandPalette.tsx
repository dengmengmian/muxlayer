import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  EXTENSION_SECTIONS,
  PRIMARY_NAV,
  CLIENTS_NAV,
  USAGE_NAV,
  ENGINE_NAV,
  SETTING_SECTIONS,
} from "@/app/routes";
import { ArrowUpRight, X } from "lucide-react";
import { toast } from "@/components/common/Toast";
import type { AppError } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { setThemePreference } from "@/lib/theme";
import { useDialogA11y } from "@/lib/useDialogA11y";
import { cn } from "@/lib/utils";
import { useGatewayStatus, useProviders } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";

interface Command {
  id: string;
  group: string;
  title: string;
  /// 额外匹配词：旧页面名、英文名，让老用户按旧叫法也找得到。
  keywords: string;
  run: () => void | Promise<void>;
}

const NAV_KEYWORDS: Record<string, string> = {
  "/": "lines routes 路由 概览 overview dashboard 首页 home failover",
  "/providers": "providers 服务商 上游",
  "/requests": "logs 日志 requests 用量 usage 费用 cost 预算 budget",
  "/sessions": "sessions history 历史 codeleveler claude codex",
  "/agents": "agent gateway 远程 remote",
  "/extensions": "extensions 扩展",
  "/clients": "tools 客户端 接入",
  "/usage": "usage 用量 费用 cost 预算 budget",
};
const SECTION_KEYWORDS: Record<string, string> = {
  mcp: "mcp servers tools 工具",
  skills: "skills 技能",
  instructions: "instructions claude.md agents.md 指令 规则",
  general:
    "general appearance language theme 主题 语言 开机启动 休眠 wake sleep",
  gateway: "gateway port 服务 端口 预算 budget 压缩 compact 重试",
  security: "security token network proxy 安全 令牌 密钥 代理",
  data: "data backup logs pricing import export 备份 导入 导出 清理 价格 日志 保留",
  diagnostics: "diagnostics health 诊断 健康 检查",
  pet: "pet 宠物 主动说话",
  clipboard: "clipboard history 剪切板 剪贴板历史",
  about: "about version update 版本 更新",
};

/// 每个字符按顺序出现即算匹配，分数最低。
function matchesInOrder(text: string, query: string): boolean {
  let index = 0;
  for (const char of text) {
    if (char === query[index]) index += 1;
  }
  return index >= query.length;
}

function score(command: Command, query: string): number {
  const title = command.title.toLowerCase();
  const keywords = `${command.group} ${command.keywords}`.toLowerCase();
  if (title.startsWith(query)) return 100;
  if (title.includes(query)) return 50;
  if (keywords.includes(query)) return 20;
  return matchesInOrder(`${title} ${keywords}`, query) ? 10 : 0;
}

export function CommandPalette({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const [focused, setFocused] = useState(0);
  const panelRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const providers = useProviders((s) => s.items);
  const running = useGatewayStatus((s) => s.value?.running ?? false);
  const { start, askStop, askRestart } = useGatewayControl();
  useDialogA11y(true, onClose, panelRef);

  useEffect(() => {
    inputRef.current?.focus();
    void useProviders.getState().refetch();
  }, []);

  const commands = useMemo((): Command[] => {
    const go = (
      group: string,
      title: string,
      to: string,
      keywords = ""
    ): Command => ({
      id: to,
      group,
      title,
      keywords,
      run: () => navigate(to),
    });
    const gateway = (id: string, title: string, run: Command["run"]) => ({
      id,
      group: t("cmd.gateway"),
      title,
      keywords: `gateway ${id} 网关`,
      run,
    });
    return [
      ...[...PRIMARY_NAV, CLIENTS_NAV, USAGE_NAV, ENGINE_NAV.service].map(
        (item) =>
          go(t("cmd.go"), t(item.labelKey), item.to, NAV_KEYWORDS[item.to])
      ),
      go(
        t("shell.network"),
        t("net.home.apps"),
        "/network/apps",
        "app policy 应用代理"
      ),
      go(
        t("shell.network"),
        t("net.home.rules"),
        "/network/rules",
        "routing 分流"
      ),
      go(
        t("shell.network"),
        t("net.group.activity"),
        "/network/connections",
        "connections 连接"
      ),
      go(
        t("shell.network"),
        t("net.home.check"),
        "/network/diagnostics",
        "network diagnostics 网络诊断"
      ),
      go(
        t("shell.network"),
        t("net.home.settings"),
        "/network/startup",
        "dns proxy settings 代理设置"
      ),
      ...EXTENSION_SECTIONS.map((key) =>
        go(
          t("cmd.extension"),
          t(`ext.${key}`),
          `/extensions/${key}`,
          SECTION_KEYWORDS[key]
        )
      ),
      ...SETTING_SECTIONS.map((key) =>
        go(
          t("cmd.setting"),
          t(`set.${key}`),
          `/settings/${key}`,
          SECTION_KEYWORDS[key]
        )
      ),
      go(t("cmd.go"), t("gw.engine"), "/gateway", "gateway 网关 端口 地址"),
      go(
        t("cmd.go"),
        t("set.diagnostics"),
        "/diagnostics",
        "diagnostics health 自检 诊断 检查"
      ),
      go(
        t("cmd.go"),
        t("cmd.pet_chat"),
        "/settings/pet/chat",
        "pet chat 宠物 聊天"
      ),
      go(
        t("cmd.go"),
        t("cmd.quick_setup"),
        "/setup",
        "quick setup wizard 快速 引导"
      ),
      ...(running
        ? [
            gateway("restart", t("gw.restart"), askRestart),
            gateway("stop", t("gw.stop"), askStop),
          ]
        : [gateway("start", t("gw.start"), start)]),
      ...(["system", "light", "dark"] as const).map((theme) => ({
        id: `theme:${theme}`,
        group: t("cmd.appearance"),
        title: t(`theme.${theme}`),
        keywords: "theme 主题 外观 暗色 亮色",
        run: () => setThemePreference(theme),
      })),
      ...providers.map((provider) =>
        go(t("cmd.provider"), provider.name, `/providers/${provider.id}`)
      ),
    ];
  }, [t, navigate, providers, running, start, askStop, askRestart]);

  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return commands;
    return commands
      .map((command) => ({ command, points: score(command, needle) }))
      .filter((entry) => entry.points > 0)
      .sort((a, b) => b.points - a.points)
      .map((entry) => entry.command);
  }, [commands, query]);

  const index = Math.min(focused, Math.max(visible.length - 1, 0));
  useEffect(() => {
    panelRef.current
      ?.querySelector('[aria-selected="true"]')
      ?.scrollIntoView?.({ block: "nearest" });
  }, [index]);

  const execute = (command: Command | undefined) => {
    if (!command) return;
    onClose();
    Promise.resolve(command.run()).catch((error: AppError) =>
      toast("error", error.message)
    );
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (event.nativeEvent.isComposing || visible.length === 0) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : visible.length - 1;
      setFocused((index + step) % visible.length);
    }
    if (event.key === "Enter") {
      event.preventDefault();
      execute(visible[index]);
    }
  };

  return (
    <div className="fixed inset-0 z-[200] flex items-start justify-center px-4 pt-[12vh]">
      <div className="absolute inset-0 bg-shade" onClick={onClose} />
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("cmd.label")}
        tabIndex={-1}
        onKeyDown={onKeyDown}
        className="relative flex max-h-[86vh] w-full max-w-[560px] flex-col overflow-hidden rounded-xl border border-border-strong bg-card shadow-pop outline-none"
      >
        <div className="flex flex-none items-center gap-2 px-[23px] pb-1 pt-[18px]">
          <h2 className="min-w-0 flex-1 text-base font-semibold">
            {t("shell.search_command")}
          </h2>
          <button
            type="button"
            aria-label={t("ui.close")}
            onClick={onClose}
            className="btn"
            data-kind="ghost"
            data-icon="true"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="flex min-h-0 flex-col gap-2 px-[23px] pb-[18px] pt-2">
          <label className="flex flex-col gap-1.5 text-[13px] text-text-secondary">
            {t("cmd.scope")}
            <input
              ref={inputRef}
              value={query}
              onChange={(event) => {
                setQuery(event.target.value);
                setFocused(0);
              }}
              role="combobox"
              aria-expanded="true"
              aria-controls="command-list"
              aria-activedescendant={
                visible[index] ? `command-${index}` : undefined
              }
              aria-label={t("cmd.placeholder")}
              placeholder={t("cmd.placeholder")}
              className="form-input"
            />
          </label>
          <div
            id="command-list"
            role="listbox"
            aria-label={t("cmd.label")}
            className="-mx-2 min-h-0 overflow-y-auto"
          >
            {visible.length === 0 ? (
              <p className="px-2.5 py-3 text-text-secondary">
                {t("cmd.empty")}
              </p>
            ) : (
              visible.map((command, i) => (
                <button
                  key={command.id}
                  id={`command-${i}`}
                  type="button"
                  role="option"
                  tabIndex={-1}
                  aria-selected={i === index}
                  onMouseMove={() => setFocused(i)}
                  onClick={() => execute(command)}
                  className={cn(
                    "flex w-full items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left",
                    i === index && "bg-hover"
                  )}
                >
                  <ArrowUpRight
                    className="h-4 w-4 flex-none text-text-muted"
                    aria-hidden="true"
                  />
                  <span className="truncate">{command.title}</span>
                </button>
              ))
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
