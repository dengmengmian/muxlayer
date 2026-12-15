/// 中英文写在同一行：漏翻一种语言会直接编译失败。
export type MessageTable = Record<string, readonly [zh: string, en: string]>;

export function pick(
  tables: MessageTable[],
  locale: "zh" | "en"
): Record<string, string> {
  const index = locale === "zh" ? 0 : 1;
  return Object.fromEntries(
    tables.flatMap((table) =>
      Object.entries(table).map(([key, value]) => [key, value[index]])
    )
  );
}
