export interface BackupContent {
  json: string;
  providers: number;
  lines: number;
  hasKeys: boolean;
}

interface BackupFile {
  version?: unknown;
  providers?: { api_key?: string | null }[];
  route_profiles?: unknown[];
}

/// 看清备份里有什么再问要不要导入。不是备份文件返回 null。
export function readBackup(json: string): BackupContent | null {
  try {
    const file = JSON.parse(json) as BackupFile | null;
    const isBackup =
      typeof file?.version === "number" &&
      Array.isArray(file.providers) &&
      Array.isArray(file.route_profiles);
    if (!isBackup) return null;
    return {
      json,
      providers: file.providers!.length,
      lines: file.route_profiles!.length,
      hasKeys: file.providers!.some(({ api_key }) => Boolean(api_key)),
    };
  } catch {
    return null;
  }
}

/// 分享码就是备份内容的 base64，按 UTF-8 编码，中文名字不会坏。
export function encodeShareCode(json: string): string {
  const bytes = new TextEncoder().encode(json);
  return btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(""));
}

export function decodeShareCode(code: string): BackupContent | null {
  try {
    const binary = atob(code.replace(/\s/g, ""));
    const bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0));
    return readBackup(new TextDecoder().decode(bytes));
  } catch {
    return null;
  }
}
