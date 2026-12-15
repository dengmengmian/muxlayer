import { describe, expect, it } from "vitest";
import type { Client } from "@/store/clients";
import { request } from "./fixtures";
import {
  buildCurl,
  clientIdOf,
  mergeWhileReading,
  messageKind,
  rangeStart,
  readCostBasis,
  readFilters,
  readPage,
  resumeCommand,
  tokenText,
  toQuery,
  totalTokens,
} from "./model";

const clients = [
  { entry: { id: "claude_code", display_name: "Claude Code" } },
] as unknown as Client[];
const now = new Date(2026, 11, 15, 9, 30);

describe("网址里的筛选", () => {
  it("换成查询条件：工具编号换成显示名，今天从本机零点算", () => {
    const filters = readFilters(
      new URLSearchParams(
        "client=claude_code&line=p1&range=today&outcome=failed&page=3"
      )
    );
    expect(toQuery(filters, 3, clients, now)).toMatchObject({
      client: "Claude Code",
      route_profile_id: "p1",
      outcome: "failed",
      from: new Date(2026, 11, 15).toISOString(),
      provider: null,
      limit: 100,
      offset: 200,
    });
  });

  it("认不出的取值当作没筛选，名单里没有的工具按原文查", () => {
    const filters = readFilters(
      new URLSearchParams("range=forever&outcome=maybe&client=Cursor")
    );
    expect(filters.range).toBe("");
    expect(filters.outcome).toBe("");
    expect(toQuery(filters, 1, clients, now).client).toBe("Cursor");
    expect(clientIdOf("Claude Code", clients)).toBe("claude_code");
    expect(readPage(new URLSearchParams("page=abc"))).toBe(1);
  });

  it("最近 24 小时是往前推的整段时间", () => {
    expect(rangeStart("24h", now)).toBe(
      new Date(2026, 11, 14, 9, 30).toISOString()
    );
    expect(rangeStart("", now)).toBeNull();
  });
});

it("正在看时来了新请求：原有的行就地更新，新行只计数", () => {
  const merged = mergeWhileReading(
    { items: [request("b"), request("a", { cost: null })], total: 2 },
    { items: [request("c"), request("b"), request("a", { cost: 1 })], total: 3 }
  );
  expect(merged.shown.items.map((item) => item.request_id)).toEqual(["b", "a"]);
  expect(merged.shown.items[1].cost).toBe(1);
  expect(merged.waiting).toBe(1);
});

it("没报告用量显示横线，不显示 0", () => {
  expect(totalTokens({ input_tokens: null, output_tokens: null })).toBeNull();
  expect(tokenText(null)).toBe("—");
  expect(tokenText(0)).toBe("0");
  expect(tokenText(12_345)).toBe("12.3K");
  expect(tokenText(2_500_000)).toBe("2.5M");
});

it("计价依据读不懂时当作没有", () => {
  expect(readCostBasis("{oops")).toBeNull();
  expect(readCostBasis(null)).toBeNull();
});

describe("复制为 cURL", () => {
  const gateway = { host: "0.0.0.0", port: 4141 };

  it("发给本机网关，令牌是占位符，内容里的密钥遮住，单引号转义", () => {
    const command = buildCurl(
      "/v1/responses",
      `{"input":"it's sk-abcdefghijklmnopqrstuvwxyz"}`,
      gateway
    );
    expect(command).toContain("curl 'http://127.0.0.1:4141/v1/responses'");
    expect(command).toContain("Bearer YOUR_LOCAL_TOKEN");
    expect(command).toContain(`it'\\''s`);
    expect(command).not.toContain("sk-abcdefghijklmnopqrstuvwxyz");
  });

  it("内容不完整就不生成", () => {
    expect(buildCurl("/v1/responses", '{"input":"cut', gateway)).toBeNull();
    expect(buildCurl("/v1/responses", null, gateway)).toBeNull();
    expect(buildCurl(null, "{}", gateway)).toBeNull();
  });
});

describe("会话", () => {
  it("按来源给出继续对话的命令，经网关的没有", () => {
    expect(resumeCommand("s", "codex_session")).toBe("codex resume s");
    expect(resumeCommand("s", "claude_session")).toBe("claude --resume s");
    expect(resumeCommand("s", "gateway")).toBeNull();
  });

  it("区分对话、工具调用和工具结果", () => {
    expect(messageKind("[Tool: Bash]")).toBe("tool_call");
    expect(messageKind("[Tool result]\nok")).toBe("tool_result");
    expect(messageKind("请解释 [Tool: Bash] 是什么")).toBe("chat");
  });
});
