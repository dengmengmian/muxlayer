import * as api from "@/lib/api";
import type { ClientId } from "@/lib/bindings";

/// 打开配置文件、生成可手工粘贴的配置片段。没有的能力就不给按钮。
export const CLIENT_FILES: Record<
  ClientId,
  { open?: () => Promise<unknown>; snippet?: () => Promise<string> }
> = {
  codex: { open: api.openCodexConfig, snippet: api.generateCodexConfig },
  claude_code: {
    open: api.openClaudeCodeConfig,
    snippet: api.generateClaudeCodeEnv,
  },
  claude_desktop: {},
  opencode: {
    open: api.openOpenCodeConfig,
    snippet: api.generateOpenCodeConfig,
  },
  gemini: { open: api.openGeminiConfig, snippet: api.generateGeminiConfig },
  atomcode: {
    open: api.openAtomCodeConfig,
    snippet: api.generateAtomCodeConfig,
  },
  kimi_cli: { open: api.openKimiConfig, snippet: api.generateKimiConfig },
  grok_build: { open: api.openGrokConfig, snippet: api.generateGrokConfig },
  deepseek_harness: { open: api.openDshConfig, snippet: api.generateDshConfig },
  codeleveler: {
    open: api.openCodelevelerConfig,
    snippet: api.generateCodelevelerConfig,
  },
};
