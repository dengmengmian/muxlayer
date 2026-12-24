import { describe, expect, it } from "vitest";
import { formatTime, localizeIssue } from "./shared";

const issue = (
  severity: "info" | "warning" | "blocking",
  code: string,
  field: string,
  message: string
) => ({ severity, code, field, message });

describe("localizeIssue", () => {
  it("keeps Chinese messages untouched for the Chinese UI", () => {
    const raw = issue(
      "warning",
      "proxy_unsupported_protocol",
      "proxies[2].type",
      "节点 VMess：协议 vmess 在 M1 不支持，未导入"
    );
    expect(localizeIssue(raw, "zh")).toBe(raw.message);
  });

  it("translates Clash import warnings instead of mixing Chinese into the English UI", () => {
    expect(
      localizeIssue(
        issue(
          "warning",
          "proxy_unsupported_protocol",
          "proxies[2].type",
          "节点 VMess：协议 vmess 在 M1 不支持，未导入"
        ),
        "en"
      )
    ).toBe("Node VMess: protocol vmess is unsupported in M1 and was skipped");
    expect(
      localizeIssue(
        issue(
          "info",
          "proxy_behavior_difference",
          "proxies[0].type",
          "节点 节点 A：Clash http 映射为 HTTP CONNECT 隧道（不支持 absolute-form 明文转发）"
        ),
        "en"
      )
    ).toBe(
      "Node 节点 A: Clash http maps to an HTTP CONNECT tunnel (absolute-form plaintext forwarding is not supported)"
    );
    expect(
      localizeIssue(
        issue(
          "info",
          "metadata_only",
          "allow-lan",
          "allow-lan 已转换：LAN 代理默认关闭，不随导入启用"
        ),
        "en"
      )
    ).toBe(
      "allow-lan converted: LAN proxy stays off and is not enabled by import"
    );
    expect(
      localizeIssue(
        issue(
          "info",
          "metadata_only",
          "log-level",
          "字段 log-level 仅保留元数据"
        ),
        "en"
      )
    ).toBe("Field log-level is kept as metadata only");
    expect(
      localizeIssue(
        issue(
          "warning",
          "unknown_section",
          "foo",
          "未识别的顶层字段 foo 已保留为元数据，未生效"
        ),
        "en"
      )
    ).toBe(
      "Unrecognized top-level field foo is kept as metadata only and has no effect"
    );
  });

  it("translates provider, MATCH, PROCESS-NAME and allow-lan differences", () => {
    expect(
      localizeIssue(
        issue(
          "warning",
          "proxy_provider_ignored",
          "proxy-providers",
          "已识别 proxy-providers，但 M1 不会自动拉取或执行外部提供者；其节点未导入"
        ),
        "en"
      )
    ).toBe(
      "proxy-providers recognized, but M1 does not fetch or run external providers; its nodes were not imported"
    );
    expect(
      localizeIssue(
        issue(
          "warning",
          "allow_lan_ignored",
          "allow-lan",
          "已忽略 allow-lan: true：外部配置不会自动开放 LAN 代理（原生默认关闭，需认证后手动开启）"
        ),
        "en"
      )
    ).toBe(
      "Ignored allow-lan: true; imported configs never open a LAN proxy automatically (off by default, requires auth and manual opt-in)"
    );
    expect(
      localizeIssue(
        issue(
          "warning",
          "default_match_missing",
          "rules",
          "未找到 MATCH/FINAL 规则；未匹配流量按 DIRECT 处理"
        ),
        "en"
      )
    ).toBe("No MATCH/FINAL rule found; unmatched traffic is handled as DIRECT");
    expect(
      localizeIssue(
        issue(
          "warning",
          "process_rule_converted",
          "rules",
          "PROCESS-NAME claude 已转换为应用策略（应用策略优先于全局规则，存在优先级差异）"
        ),
        "en"
      )
    ).toBe(
      "PROCESS-NAME claude converted to an app policy (app policies run before global rules; precedence differs)"
    );
  });
});

describe("formatTime", () => {
  it("uses a locale-neutral 24h clock without Chinese AM/PM words", () => {
    const formatted = formatTime(new Date(2026, 11, 24, 20, 47, 42).getTime());
    expect(formatted).toBe("20:47:42");
    expect(formatted).toMatch(/^\d{2}:\d{2}:\d{2}$/);
    expect(formatTime(null)).toBe("—");
  });
});
