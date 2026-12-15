import { describe, expect, it } from "vitest";
import { decodeShareCode, encodeShareCode, readBackup } from "./backupFile";

const backup = JSON.stringify({
  version: 1,
  providers: [{ name: "深度求索 🐳", api_key: null }],
  route_profiles: [{}, {}],
});

describe("backup file", () => {
  it("分享码来回转换不丢中文，允许换行", () => {
    const code = encodeShareCode(backup);
    expect(decodeShareCode(`${code.slice(0, 20)}\n ${code.slice(20)}`)).toEqual(
      { json: backup, providers: 1, lines: 2, hasKeys: false }
    );
  });

  it("认得出备份里有没有密钥", () => {
    const json = backup.replace("null", '"secret"');
    expect(readBackup(json)?.hasKeys).toBe(true);
  });

  it("不是备份的内容一律不收", () => {
    for (const text of ["", "null", "{}", "[]", "not json"]) {
      expect(readBackup(text)).toBeNull();
    }
    expect(decodeShareCode("不是分享码")).toBeNull();
  });
});
