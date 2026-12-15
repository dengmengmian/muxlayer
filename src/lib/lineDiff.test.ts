import { describe, expect, it } from "vitest";
import { diffBlocks, lineDiff } from "./lineDiff";

const compact = (before: string, after: string) =>
  lineDiff(before, after).map(
    ({ kind, text }) => ({ same: " ", added: "+", removed: "-" })[kind] + text
  );

describe("lineDiff", () => {
  it("只标出真正变了的行", () => {
    expect(compact("a\nb\nc", "a\nx\nc")).toEqual([" a", "-b", "+x", " c"]);
  });

  it("中间插入和删除时保留两边共有的行", () => {
    expect(compact("a\nb\nc\nd", "a\nc\nnew\nd")).toEqual([
      " a",
      "-b",
      " c",
      "+new",
      " d",
    ]);
  });

  it("内容相同就没有改动", () => {
    expect(lineDiff("a\nb", "a\nb").every((l) => l.kind === "same")).toBe(true);
  });

  it("重复的行不会被两头各算一次", () => {
    expect(compact("a\na", "a")).toEqual([" a", "-a"]);
  });

  it("折叠远离改动的相同行，并说出折叠了多少行", () => {
    const before = Array.from({ length: 10 }, (_, i) => `l${i}`).join("\n");
    const blocks = diffBlocks(lineDiff(before, `${before}\nend`), 1);
    expect(blocks[0]).toEqual({ kind: "skipped", count: 9 });
    expect(blocks[1]).toMatchObject({ kind: "lines" });
  });
});
