import { tileTone } from "@/lib/tiles";

/// 扩展与指令页里同一个来源始终用同一种颜色。
const TONES: Record<string, string> = {
  codex: "blue",
  claude: "orange",
  claude_code: "orange",
  opencode: "violet",
  gemini: "teal",
};

export function sourceTone(source: string): string {
  return TONES[source] ?? tileTone(source);
}
