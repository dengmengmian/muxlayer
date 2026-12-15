import { describe, expect, it } from "vitest";
import {
  conditionMessages,
  groupLines,
  isDown,
  memberMessage,
  memberViews,
  nowMessage,
} from "./model";
import { active, line, member } from "./fixtures";

const describeWith = {
  failure: (kind: string) => kind,
  until: () => "3 分钟",
  conditions: () => "带图片",
};
const messagesOf = (status: ReturnType<typeof line>) =>
  memberViews(status).map((view) => memberMessage(view, status, describeWith));

describe("线路此刻在做什么", () => {
  it("没有请求就是空闲，不把预计使用说成正在应答", () => {
    const idle = line([member("a")]);
    expect(nowMessage(idle).message).toEqual(["lines.now.idle"]);
    expect(memberViews(idle)[0].tone).toBe("neutral");
  });

  it("首选配的是 A，实际由 B 应答时显示 B", () => {
    const status = line([member("a"), member("b")], { active: [active("b")] });
    expect(nowMessage(status).message).toEqual([
      "lines.now.active",
      { provider: "B" },
    ]);
    expect(memberViews(status).map((v) => v.tone)).toEqual(["neutral", "live"]);
  });

  it("并发时列出全部应答中的供应商", () => {
    const status = line([member("a"), member("b")], {
      active: [active("a"), active("b")],
    });
    expect(nowMessage(status).message).toEqual([
      "lines.now.active_many",
      { provider: "A、B", n: 2 },
    ]);
  });

  it("切换中写清楚从谁换到谁", () => {
    const status = line([member("a"), member("b")], {
      active: [
        active("b", {
          phase: "switching",
          abandoned: [
            {
              attempt: {
                index: 0,
                provider_id: "a",
                provider_name: "A",
                model: "m",
              },
              error_code: "RATE_LIMITED",
              status_code: 429,
              skipped: false,
            },
          ],
        }),
      ],
    });
    expect(nowMessage(status)).toEqual({
      tone: "warn",
      message: ["lines.now.switching", { from: "A", to: "B" }],
    });
  });
});

describe("供应商的状态", () => {
  it("缺密钥、冷却、失败都不显示成可用", () => {
    const status = line([
      member("a", { state: "missing_credential" }),
      member("b", {
        state: "cooling_down",
        cooldown_until: "2026-12-15T00:03:00Z",
      }),
      member("c", {
        state: "failing",
        last_failure: {
          at: "",
          kind: "auth",
          status_code: 401,
          request_id: "r",
        },
      }),
    ]);
    expect(messagesOf(status)).toEqual([
      ["lines.member.missing_credential"],
      ["lines.member.cooling", { time: "3 分钟" }],
      ["lines.member.failing", { why: "auth" }],
    ]);
  });

  it("固定模式下备用不参与，但带分流条件的仍会被用到", () => {
    const status = line(
      [
        member("a"),
        member("b"),
        member("c", { routing_conditions: '{"has_images":true}' }),
      ],
      {},
      { mode: "manual" }
    );
    expect(messagesOf(status)).toEqual([
      ["lines.member.preferred"],
      ["lines.member.off_fixed"],
      ["lines.member.only", { what: "带图片" }],
    ]);
  });

  it("备用的序号跳过首选和分流的", () => {
    const status = line([
      member("a"),
      member("c", { routing_conditions: '{"has_images":true}' }),
      member("b"),
    ]);
    expect(messagesOf(status)[2]).toEqual(["lines.member.backup", { n: 1 }]);
  });
});

describe("线路分组", () => {
  it("同一协议只算一条线路，生效的是当前方案", () => {
    const other = line(
      [member("b")],
      { is_effective: false },
      { id: "p2", name: "省钱" }
    );
    const groups = groupLines({
      lines: [other, line([member("a")])],
      budget: "normal",
      unassigned_active: [],
    });
    expect(groups).toHaveLength(1);
    expect(groups[0].current?.profile.id).toBe("p1");
    expect(isDown(groups[0])).toBe(false);
  });

  it("后端说没人能接时算断", () => {
    const [group] = groupLines({
      lines: [line([member("a")], { expected: null })],
      budget: "normal",
      unassigned_active: [],
    });
    expect(isDown(group)).toBe(true);
  });
});

it("分流条件翻成人话，损坏的不硬猜", () => {
  expect(
    conditionMessages('{"model_name_match":["haiku"],"has_images":false}')
  ).toEqual([["cond.model", { v: "haiku" }], ["cond.no_images"]]);
  expect(conditionMessages("{oops")).toEqual([]);
});
