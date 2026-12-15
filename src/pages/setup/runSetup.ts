import { CUSTOM_PROVIDER } from "@/types/provider";
import * as api from "@/lib/api";
import { fetchDetectAndPersistProviderModels } from "@/lib/providerAutoSetup";
import { resolveProviderPresetForKey } from "@/data/providerPresets";
import { uniqueName } from "@/pages/providers/model";
import { lineProtocolOf } from "@/store/clients";
import type {
  ClientChangePreview,
  ClientId,
  ClientRegistryEntry,
  StepOutcome,
} from "@/lib/bindings";

export const SETUP_STEPS = [
  "provider",
  "models",
  "gateway",
  "clients",
  "verify",
] as const;
export type SetupStep = (typeof SETUP_STEPS)[number];

export interface ProviderDraft {
  type: string;
  name: string;
  apiKey: string;
  baseUrl: string;
  model: string;
}

export interface SetupTarget {
  entry: ClientRegistryEntry;
  preview: ClientChangePreview;
}

/// 失败时给界面的原因。messageKey 是界面文案，detail 是后端原话。
export class SetupFailure extends Error {
  readonly messageKey?: string;
  readonly status?: number;
  constructor(detail: string, messageKey?: string, status?: number) {
    super(detail);
    this.messageKey = messageKey;
    this.status = status;
  }
}

/// 保存过的供应商要复用：重试时更新它，不新建第二个。
export async function saveProvider(
  draft: ProviderDraft,
  existingId: string | null
): Promise<string> {
  const apiKey = draft.apiKey.trim();
  const isCustom = draft.type === CUSTOM_PROVIDER;
  const preset = isCustom
    ? null
    : resolveProviderPresetForKey(draft.type, apiKey);
  const baseUrl = preset?.baseUrl ?? draft.baseUrl.trim();
  const model = preset?.defaultModel ?? draft.model.trim();
  const capabilities = isCustom
    ? await api.seedModelCapabilities(draft.type, [model]).catch(() => null)
    : null;
  const providers = await api.listProviders();
  const others = providers.filter((item) => item.id !== existingId);
  // 安装时自带的、还没填密钥的同类供应商：直接填上，不再多建一个。
  const blank = existingId
    ? undefined
    : others.find(
        (item) =>
          item.provider_type === draft.type &&
          item.availability === "missing_credentials"
      );
  const input = {
    name:
      blank?.name ??
      uniqueName(
        draft.name,
        others.map((item) => item.name)
      ),
    provider_type: draft.type,
    base_url: baseUrl,
    api_key: apiKey,
    default_model: model,
    reasoning_model: preset?.reasoningModel ?? undefined,
    supported_models: isCustom ? JSON.stringify([model]) : undefined,
    model_capabilities: capabilities ? JSON.stringify(capabilities) : undefined,
    protocol: JSON.stringify(preset?.protocols ?? ["openai_chat_completions"]),
    timeout_seconds: 120,
    enabled: true,
    anthropic_base_url: preset?.anthropicBaseUrl ?? undefined,
    responses_base_url: preset?.responsesBaseUrl ?? undefined,
    extra_headers: preset?.extraHeaders ?? undefined,
    auto_cache_control: true,
  };
  const savedId = existingId ?? blank?.id;
  if (!savedId) return (await api.createProvider(input)).id;
  await api.updateProvider(savedId, input);
  return savedId;
}

/// 只补没有可用首选的默认线路（全新安装的占位供应商没有密钥）。
/// 用户已经配好的线路一条都不动。
export async function fillEmptyLines(providerId: string): Promise<void> {
  // 全局备用已经有能用的就不换：那是用户选的，换了可能多花钱。
  const hasFallback = (await api.listProviders()).some(
    (item) => item.is_active && item.availability !== "missing_credentials"
  );
  if (!hasFallback) await api.setActiveProvider(providerId);
  const changes = await api.previewRoutePrimaryChange(providerId);
  const unusable = changes.filter(
    (route) =>
      route.is_default &&
      route.changed &&
      !route.blocked_code &&
      (!route.from_availability ||
        route.from_availability === "missing_credentials")
  );
  if (unusable.length === 0) return;
  await api.applyRoutePrimaryChange(
    providerId,
    unusable.map(({ profile_id, version }) => ({ profile_id, version }))
  );
}

export async function readModels(id: string, type: string): Promise<void> {
  // 自定义接口常常没有模型列表，以用户填的模型为准。
  if (type === CUSTOM_PROVIDER) return;
  const { models } = await fetchDetectAndPersistProviderModels(id, type);
  if (models.length === 0) throw new SetupFailure("", "setup.no_models");
}

/// 已经在运行时启动会报错，以真实状态为准。
/// 工具接到网关后就离不开它，所以起来之后一并打开「打开 MuxLayer 时启动网关」。
export async function ensureGateway(): Promise<void> {
  const before = await api.getGatewayStatus();
  if (!before.running) await api.startGateway();
  const after = await api.getGatewayStatus();
  if (!after.running) throw new SetupFailure("", "setup.not_running");
  await api.updateGatewaySettings({ auto_start: true });
}

export async function writeClients(targets: SetupTarget[]): Promise<void> {
  for (const { entry } of targets) {
    const request = { kind: "connect", client: entry.id } as const;
    // 网关启动后地址可能变了，以写入前最后一次对比为准。
    const { has_changes, fingerprint } = await api.previewClientChange(request);
    if (has_changes) await api.executeClientChange(request, fingerprint);
  }
}

/// 每条线路只发一个真实请求，不给每个工具都花一次钱。
export function pickProbeClients(targets: SetupTarget[]): ClientId[] {
  const byLine = new Map<string, ClientId>();
  for (const { entry } of targets) {
    const protocol = lineProtocolOf(entry);
    if (!byLine.has(protocol)) byLine.set(protocol, entry.id);
  }
  return [...byLine.values()];
}

export async function verifyClients(targets: SetupTarget[]): Promise<void> {
  for (const client of pickProbeClients(targets)) {
    const report = await api.runClientConnectionTest(client, "confirmed");
    if (report.verdict === "passed") continue;
    const failed = report.steps
      .map((step) => step.outcome)
      .find(
        (outcome): outcome is Extract<StepOutcome, { state: "failed" }> =>
          outcome.state === "failed"
      );
    throw new SetupFailure(
      failed?.detail ?? "",
      failed ? `client.reason.${failed.reason}` : undefined,
      failed?.http_status ?? undefined
    );
  }
}
