// 供应商/工具的小色块：名字首字母 + 按名字固定下来的颜色。
const TONES = ["blue", "orange", "teal", "violet"] as const;

export function tileTone(seed: string): (typeof TONES)[number] {
  let hash = 0;
  for (const char of seed) hash = (hash * 31 + char.codePointAt(0)!) >>> 0;
  return TONES[hash % TONES.length];
}

export function tileInitial(name: string): string {
  return [...name.trim()][0]?.toUpperCase() ?? "?";
}
