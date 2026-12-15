// 测试用的造数工具，只给 *.test 文件引用。
import type { ActiveRequest, LineMember, LineStatus } from "@/lib/bindings";

export function member(
  id: string,
  patch: Partial<LineMember> = {}
): LineMember {
  return {
    provider_id: id,
    provider_name: id.toUpperCase(),
    position: 0,
    state: "healthy",
    cooldown_until: null,
    last_success_at: null,
    last_failure: null,
    model_override: null,
    routing_conditions: null,
    ...patch,
  };
}

export function active(
  providerId: string | null,
  patch: Partial<ActiveRequest> = {}
): ActiveRequest {
  return {
    request_id: `r-${providerId}`,
    client: "codex",
    route: "/v1/responses",
    route_profile_id: "p1",
    started_at: "2026-12-15T00:00:00Z",
    phase: "streaming" as ActiveRequest["phase"],
    current: providerId
      ? {
          index: 0,
          provider_id: providerId,
          provider_name: providerId.toUpperCase(),
          model: "m",
        }
      : null,
    abandoned: [],
    ...patch,
  };
}

export function line(
  members: LineMember[],
  patch: Partial<LineStatus> = {},
  profile: Partial<LineStatus["profile"]> = {}
): LineStatus {
  const [first] = members;
  return {
    profile: {
      id: "p1",
      name: "默认",
      input_protocol: "openai_responses",
      mode: "failover",
      selection_strategy: "priority",
      active_provider_id: first?.provider_id ?? null,
      active_provider_name: first?.provider_name ?? null,
      enabled: true,
      is_default: true,
      providers_count: members.length,
      created_at: "",
      updated_at: "",
      primary_provider_id: first?.provider_id ?? null,
      primary_provider_name: first?.provider_name ?? null,
      in_effect: true,
      not_in_effect_reason: null,
      version: "v1",
      ...profile,
    },
    is_effective: true,
    preferred_provider_id: first?.provider_id ?? null,
    expected: first
      ? {
          provider_id: first.provider_id,
          provider_name: first.provider_name,
          model: "m",
          reason: "preferred",
        }
      : null,
    blocked_code: null,
    has_conditions: false,
    members,
    active: [],
    last_answer: null,
    last_switch: null,
    last_failure: null,
    ...patch,
  };
}
