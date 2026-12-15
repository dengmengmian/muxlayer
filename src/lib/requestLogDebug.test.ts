import { describe, expect, it } from "vitest";
import {
  buildReproPackage,
  cacheHitRatePercent,
  estimateCacheSavingsUsd,
  redactSecrets,
} from "./requestLogDebug";

describe("redactSecrets", () => {
  it("masks sk- api keys", () => {
    const out = redactSecrets(
      "api_key is sk-abcdefghijklmnopqrstuvwxyz in body"
    );
    expect(out).not.toContain("sk-abcdefghijklmnopqrstuvwxyz");
    expect(out).toContain("sk-");
    expect(out).toContain("••••");
  });

  it("masks Bearer tokens", () => {
    const out = redactSecrets(
      "Authorization: Bearer sk-abcdefghijklmnopqrstuvwxyz"
    );
    expect(out).not.toContain("sk-abcdefghijklmnopqrstuvwxyz");
  });
});

describe("buildReproPackage", () => {
  it("包含每一次尝试，错误信息里的密钥也遮住", () => {
    const pkg = buildReproPackage({
      request_id: "req_1",
      app_version: "1",
      include_bodies: false,
      attempts: [
        {
          log_id: "l1",
          index: 0,
          provider: "A",
          provider_id: "a",
          model: "m",
          status_code: 401,
          latency_ms: 5,
          failure_kind: "auth",
          error_code: null,
          error_message: "bad key sk-abcdefghijklmnopqrstuvwxyz",
          finished_at: "",
          input_tokens: null,
          output_tokens: null,
          cache_read_tokens: null,
          cache_write_tokens: null,
          cost: null,
          cost_basis: null,
        },
      ],
    });
    expect(JSON.parse(pkg).attempts[0].failure_kind).toBe("auth");
    expect(pkg).not.toContain("sk-abcdefghijklmnopqrstuvwxyz");
  });

  it("redacts keys and keeps metadata", () => {
    const pkg = buildReproPackage({
      request_id: "req_1",
      app_version: "1.5.1",
      include_bodies: true,
      error_message: "bad sk-abcdefghijklmnopqrstuvwxyz",
      raw_request: '{"api_key":"sk-abcdefghijklmnopqrstuvwxyz"}',
      trace_json: JSON.stringify({
        route_decision: { profile_name: "default" },
      }),
    });
    expect(pkg).not.toContain("sk-abcdefghijklmnopqrstuvwxyz");
    expect(pkg).toContain("req_1");
    expect(pkg).toContain("secrets_redacted");
    expect(pkg).toContain("route_decision");
  });

  it("omits bodies when include_bodies is false", () => {
    const pkg = buildReproPackage({
      request_id: "req_2",
      app_version: "1.5.1",
      include_bodies: false,
      raw_request: '{"secret":"sk-abcdefghijklmnopqrstuvwxyz"}',
    });
    const parsed = JSON.parse(pkg) as Record<string, unknown>;
    expect(parsed.raw_request).toBeUndefined();
  });
});

describe("cacheHitRatePercent", () => {
  it("returns null when there is no volume", () => {
    expect(cacheHitRatePercent(0, 0, 0)).toBeNull();
  });

  it("stays in 0–100 when OpenAI counts cache inside input", () => {
    expect(cacheHitRatePercent(50, 0, 100)).toBeCloseTo(33.333, 2);
  });

  it("is 100 when every input token was a cache read", () => {
    expect(cacheHitRatePercent(100, 0, 0)).toBe(100);
  });
});

describe("estimateCacheSavingsUsd", () => {
  it("returns null without real cache read data", () => {
    expect(estimateCacheSavingsUsd(0, 3)).toBeNull();
    expect(estimateCacheSavingsUsd(1000, null)).toBeNull();
  });

  it("estimates 90% of input price for cache hits", () => {
    // 1M tokens * $3/M * 0.9 = $2.7
    expect(estimateCacheSavingsUsd(1_000_000, 3)).toBeCloseTo(2.7);
  });
});
