#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import prettier from "prettier";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const catalogDir = path.join(root, "provider-catalog", "providers");
const tsOut = path.join(root, "src", "data", "generatedProviderCatalog.ts");
const rustOut = path.join(
  root,
  "src-tauri",
  "src",
  "storage",
  "generated_provider_catalog.rs"
);
const readmeOut = path.join(root, "README.md");
const readmeZhOut = path.join(root, "README_ZH.md");
const check = process.argv.includes("--check");

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, "utf8"));
}

const KNOWN_PROTOCOLS = [
  "openai_chat_completions",
  "openai_responses",
  "anthropic_messages",
];

function assert(condition, message) {
  if (!condition) {
    throw new Error(message);
  }
}

function validateProvider(provider, file) {
  assert(provider.schemaVersion === 1, `${file}: schemaVersion must be 1`);
  assert(
    typeof provider.type === "string" && provider.type,
    `${file}: type is required`
  );
  assert(
    typeof provider.displayName === "string" && provider.displayName,
    `${file}: displayName is required`
  );
  assert(
    Array.isArray(provider.protocols) && provider.protocols.length > 0,
    `${file}: protocols are required`
  );
  assert(
    typeof provider.defaultModel === "string",
    `${file}: defaultModel is required`
  );
  assert(
    Array.isArray(provider.supportedModels),
    `${file}: supportedModels must be an array`
  );
  assert(Array.isArray(provider.models), `${file}: models must be an array`);
  const ids = new Set(provider.models.map((model) => model.id));
  if (
    provider.defaultModel &&
    provider.models.length > 0 &&
    ids.size > 0 &&
    !ids.has("*")
  ) {
    assert(
      ids.has(provider.defaultModel) ||
        provider.supportedModels.includes(provider.defaultModel),
      `${file}: defaultModel is not listed in models or supportedModels`
    );
  }
  if (provider.reasoningModel && ids.size > 0 && !ids.has("*")) {
    assert(
      ids.has(provider.reasoningModel),
      `${file}: reasoningModel is not listed in models`
    );
  }
  if (provider.recommendedMapping) {
    for (const key of [
      "codexPrimaryTarget",
      "codexMiniTarget",
      "claudePrimaryTarget",
      "claudeSmallTarget",
    ]) {
      assert(
        ["default", "reasoning"].includes(provider.recommendedMapping[key]),
        `${file}: recommendedMapping.${key} must be default or reasoning`
      );
    }
    assert(
      typeof provider.recommendedMapping.repairLegacy1m === "boolean",
      `${file}: recommendedMapping.repairLegacy1m must be boolean`
    );
  }
  if (provider.sync) {
    assert(
      typeof provider.sync.modelsUrl === "string" && provider.sync.modelsUrl,
      `${file}: sync.modelsUrl is required`
    );
    assert(
      typeof provider.sync.envVar === "string" ||
        Array.isArray(provider.sync.envVar),
      `${file}: sync.envVar must be a string or array`
    );
    assert(
      !provider.sync.authHeader ||
        ["bearer", "x-api-key", "query:key", "none"].includes(
          provider.sync.authHeader
        ) ||
        provider.sync.authHeader.startsWith("header:"),
      `${file}: sync.authHeader is unsupported`
    );
  }
  for (const id of provider.supportedModels) {
    assert(
      typeof id === "string",
      `${file}: supported model ids must be strings`
    );
  }
  for (const protocol of provider.protocols) {
    assert(
      KNOWN_PROTOCOLS.includes(protocol),
      `${file}: unknown protocol ${protocol}`
    );
  }
  if (provider.protocols.includes("openai_responses")) {
    assert(
      typeof provider.endpoints?.responsesBaseUrl === "string" &&
        provider.endpoints.responsesBaseUrl,
      `${file}: openai_responses requires endpoints.responsesBaseUrl`
    );
  }
  // responsesModels / responsesCustomTools 声明的是「上游 Responses API 能吃下
  // 什么」,与我们默不默认走直通无关 —— 用户手动填 responses base URL 时,网关
  // 靠这两张表决定该直通还是回落,所以不要求 protocols 里有 openai_responses。
  if (provider.responsesCustomTools !== undefined) {
    assert(
      Array.isArray(provider.responsesCustomTools),
      `${file}: responsesCustomTools must be an array`
    );
  }
  if (provider.responsesModels !== undefined) {
    assert(
      Array.isArray(provider.responsesModels) &&
        provider.responsesModels.length > 0,
      `${file}: responsesModels must be a non-empty array`
    );
    const known = new Set([
      ...provider.supportedModels,
      ...provider.models.map((model) => model.id),
    ]);
    for (const id of provider.responsesModels) {
      assert(
        known.has(id),
        `${file}: responsesModels entry ${id} is not a known model`
      );
    }
  }
  for (const model of provider.models) {
    assert(
      typeof model.id === "string" && model.id,
      `${file}: model id is required`
    );
    if (model.capabilities) {
      assert(
        Array.isArray(model.capabilities),
        `${file}: ${model.id} capabilities must be an array`
      );
    }
    if (model.pricing) {
      assert(
        typeof model.pricing.inputPerMillion === "number",
        `${file}: ${model.id} pricing.inputPerMillion must be a number`
      );
      assert(
        typeof model.pricing.outputPerMillion === "number",
        `${file}: ${model.id} pricing.outputPerMillion must be a number`
      );
    }
    if (model.contextWindow !== undefined) {
      assert(
        Number.isInteger(model.contextWindow) && model.contextWindow > 0,
        `${file}: ${model.id} contextWindow must be a positive integer`
      );
    }
  }
  const modelById = new Map(provider.models.map((model) => [model.id, model]));
  for (const [role, id] of [
    ["defaultModel", provider.defaultModel],
    ["reasoningModel", provider.reasoningModel],
  ]) {
    if (!id) continue;
    const model = modelById.get(id);
    if (!model) continue;
    assert(
      model.pricing &&
        typeof model.pricing.inputPerMillion === "number" &&
        typeof model.pricing.outputPerMillion === "number",
      `${file}: ${role} '${id}' is listed in models[] but has no pricing. Set pricing (use 0/0 if the model is actually free). Omitting pricing is not free.`
    );
  }
}

function loadCatalog() {
  const files = fs
    .readdirSync(catalogDir)
    .filter((file) => file.endsWith(".json"))
    .sort();
  return files
    .map((file) => {
      const provider = readJson(path.join(catalogDir, file));
      validateProvider(provider, file);
      return provider;
    })
    .sort(
      (a, b) =>
        (a.order ?? 9999) - (b.order ?? 9999) || a.type.localeCompare(b.type)
    );
}

function tsString(value) {
  return JSON.stringify(value, null, 2);
}

async function renderTs(providers) {
  const byType = Object.fromEntries(
    providers.map((provider) => [provider.type, provider])
  );
  const presets = Object.fromEntries(
    providers.map((provider) => [
      provider.type,
      {
        baseUrl: defaultBaseUrl(provider),
        protocols: provider.protocols,
        defaultModel: provider.defaultModel,
        ...(provider.reasoningModel
          ? { reasoningModel: provider.reasoningModel }
          : {}),
        ...(defaultAnthropicBaseUrl(provider)
          ? { anthropicBaseUrl: defaultAnthropicBaseUrl(provider) }
          : {}),
        ...(provider.endpoints.responsesBaseUrl
          ? { responsesBaseUrl: provider.endpoints.responsesBaseUrl }
          : {}),
        ...(provider.extraHeaders
          ? { extraHeaders: provider.extraHeaders }
          : {}),
      },
    ])
  );

  return prettier.format(
    `// Generated by scripts/generate-provider-catalog.mjs. Do not edit by hand.

export const GENERATED_PROVIDER_CATALOG = ${tsString(byType)} as const;

export const GENERATED_PROVIDER_PRESETS = ${tsString(presets)} as const;

export const GENERATED_MIMO_ENDPOINTS = ${tsString(byType.mimo.endpoints)} as const;

export const GENERATED_DEEPSEEK_SUPPORTED_MODELS = ${tsString(byType.deepseek.supportedModels)} as const;
`,
    { parser: "typescript" }
  );
}

function rustStr(value) {
  return JSON.stringify(value);
}

function rustStringArray(values) {
  return `&[${values.map(rustStr).join(", ")}]`;
}

function rustStringArrayMultiline(values, baseIndent) {
  const itemIndent = `${baseIndent}    `;
  return `&[\n${values.map((value) => `${itemIndent}${rustStr(value)},`).join("\n")}\n${baseIndent}]`;
}

function rustFloat(value) {
  return Number.isInteger(value) ? `${value}.0` : String(value);
}

function defaultBaseUrl(provider) {
  return provider.type === "mimo"
    ? provider.endpoints.payg.baseUrl
    : provider.endpoints.baseUrl;
}

function defaultAnthropicBaseUrl(provider) {
  return provider.type === "mimo"
    ? provider.endpoints.payg.anthropicBaseUrl
    : provider.endpoints.anthropicBaseUrl;
}

function formatRust(source) {
  try {
    return execFileSync("rustfmt", ["--emit", "stdout"], {
      input: source,
      encoding: "utf8",
      maxBuffer: 1024 * 1024,
    });
  } catch (error) {
    throw new Error(
      `rustfmt failed while generating provider catalog: ${error.message}`
    );
  }
}

function renderRust(providers) {
  const byType = Object.fromEntries(
    providers.map((provider) => [provider.type, provider])
  );
  const mimoRegions = Object.entries(byType.mimo.endpoints.tokenPlanRegions);
  const defaultTokenPlan = byType.mimo.endpoints.tokenPlanRegions.cn;
  const regionNames = mimoRegions.map(([region]) => rustStr(region)).join(", ");
  const regionTuples = mimoRegions
    .map(
      ([region, urls]) => `    (
        ${rustStr(region)},
        ${rustStr(urls.baseUrl)},
        ${rustStr(urls.anthropicBaseUrl)},
    ),`
    )
    .join("\n");
  const responsesModelTuples = providers
    .filter((provider) => provider.responsesModels)
    .map(
      (provider) => `    (
        ${rustStr(provider.type)},
        ${rustStringArrayMultiline(provider.responsesModels, "        ")},
    ),`
    )
    .join("\n");
  const responsesCustomToolTuples = providers
    .filter((provider) => provider.responsesCustomTools)
    .map(
      (provider) => `    (
        ${rustStr(provider.type)},
        ${rustStringArrayMultiline(provider.responsesCustomTools, "        ")},
    ),`
    )
    .join("\n");
  const capabilityTuples = providers
    .flatMap((provider) =>
      provider.models
        .filter((model) => model.capabilities)
        .map((model) => ({ provider, model }))
    )
    .map(
      ({ provider, model }) => `    (
        ${rustStr(provider.type)},
        ${rustStr(model.id)},
        ${rustStringArrayMultiline(model.capabilities, "        ")},
    ),`
    )
    .join("\n");
  const pricingTuples = providers
    .flatMap((provider) =>
      provider.models
        .filter((model) => model.pricing)
        .map((model) => ({ provider, model }))
    )
    .map(
      ({ provider, model }) =>
        `    (${rustStr(provider.type)}, ${rustStr(model.id)}, ${rustFloat(model.pricing.inputPerMillion)}, ${rustFloat(model.pricing.outputPerMillion)}),`
    )
    .join("\n");
  const contextWindowTuples = providers
    .flatMap((provider) =>
      provider.models
        .filter((model) => typeof model.contextWindow === "number")
        .map((model) => ({ provider, model }))
    )
    .map(
      ({ provider, model }) =>
        `    (${rustStr(provider.type)}, ${rustStr(model.id)}, ${model.contextWindow}),`
    )
    .join("\n");
  const deprecatedTuples = providers
    .flatMap((provider) =>
      (provider.deprecatedModels ?? []).map((model) => ({ provider, model }))
    )
    .map(
      ({ provider, model }) =>
        `    (${rustStr(provider.type)}, ${rustStr(model)}),`
    )
    .join("\n");
  const mappingTuples = providers
    .filter((provider) => provider.recommendedMapping)
    .map((provider) => {
      const mapping = provider.recommendedMapping;
      return `    (
        ${rustStr(provider.type)},
        ${rustStr(mapping.codexPrimaryTarget)},
        ${rustStr(mapping.codexMiniTarget)},
        ${rustStr(mapping.claudePrimaryTarget)},
        ${rustStr(mapping.claudeSmallTarget)},
        ${mapping.repairLegacy1m},
    ),`;
    })
    .join("\n");

  return formatRust(`// Generated by scripts/generate-provider-catalog.mjs. Do not edit by hand.

pub const MIMO_PAYG_BASE_URL: &str = ${rustStr(byType.mimo.endpoints.payg.baseUrl)};
pub const MIMO_PAYG_ANTHROPIC_URL: &str = ${rustStr(byType.mimo.endpoints.payg.anthropicBaseUrl)};
pub const MIMO_TOKEN_PLAN_DEFAULT_BASE_URL: &str = ${rustStr(defaultTokenPlan.baseUrl)};
pub const MIMO_TOKEN_PLAN_DEFAULT_ANTHROPIC_URL: &str =
    ${rustStr(defaultTokenPlan.anthropicBaseUrl)};
pub const MIMO_TOKEN_PLAN_REGIONS: &[&str] = &[${regionNames}];
pub const MIMO_TOKEN_PLAN_ENDPOINTS: &[(&str, &str, &str)] = &[
${regionTuples}
];

pub const DEEPSEEK_BASE_URL: &str = ${rustStr(byType.deepseek.endpoints.baseUrl)};
pub const DEEPSEEK_RESPONSES_URL: &str = ${rustStr(byType.deepseek.endpoints.responsesBaseUrl ?? byType.deepseek.endpoints.baseUrl)};
pub const DEEPSEEK_ANTHROPIC_URL: &str = ${rustStr(byType.deepseek.endpoints.anthropicBaseUrl)};
pub const DEEPSEEK_REASONING_MODEL: &str = ${rustStr(byType.deepseek.reasoningModel)};
pub const DEEPSEEK_SUPPORTED_MODELS_JSON: &str = ${rustStr(JSON.stringify(byType.deepseek.supportedModels))};

/// Models that can be passed through natively to the provider's Responses API.
/// A provider listed here is restricted to these models; providers absent from
/// this table have no restriction.
pub const RESPONSES_NATIVE_MODELS: &[(&str, &[&str])] = &[
${responsesModelTuples}
];

/// Custom tools (\`{"type":"custom"}\`) the provider's Responses API accepts.
/// A request carrying any other custom tool is rejected upstream, so it must
/// fall back to the conversion path. Providers absent from this table are
/// assumed to accept anything.
pub const RESPONSES_NATIVE_CUSTOM_TOOLS: &[(&str, &[&str])] = &[
${responsesCustomToolTuples}
];

pub const MODEL_CAPABILITIES: &[(&str, &str, &[&str])] = &[
${capabilityTuples}
];

pub const MODEL_PRICING_DEFAULTS: &[(&str, &str, f64, f64)] = &[
${pricingTuples}
];

pub const MODEL_CONTEXT_WINDOW: &[(&str, &str, u32)] = &[
${contextWindowTuples}
];

pub const DEPRECATED_MODELS: &[(&str, &str)] = &[
${deprecatedTuples}
];

pub const RECOMMENDED_MAPPING_PROFILES: &[(&str, &str, &str, &str, &str, bool)] = &[
${mappingTuples}
];
`);
}

function protocolLabel(protocols) {
  const parts = [];
  if (protocols.includes("openai_chat_completions")) parts.push("Chat");
  if (protocols.includes("openai_responses")) parts.push("Responses");
  if (protocols.includes("anthropic_messages")) parts.push("Anthropic");
  return parts.join(" + ") || protocols.join(" + ");
}

function renderProviderTable(providers, lang) {
  const header =
    lang === "zh"
      ? "| Provider | 类型 | 原生协议 | 专属处理 |\n|---|---|---|---|"
      : "| Provider | Type | Native Protocols | Provider-Specific Handling |\n|---|---|---|---|";
  const rows = providers.map((provider) => {
    const name =
      lang === "zh"
        ? (provider.displayNameZh ?? provider.displayName)
        : provider.displayName;
    const handling =
      provider.docs?.[lang === "zh" ? "handlingZh" : "handlingEn"] ??
      (lang === "zh" ? "通用" : "Generic");
    return `| ${name} | \`${provider.type}\` | ${protocolLabel(provider.protocols)} | ${handling} |`;
  });
  return [header, ...rows].join("\n");
}

function replaceBetweenMarkers(file, startMarker, endMarker, content) {
  const current = fs.readFileSync(file, "utf8");
  const start = current.indexOf(startMarker);
  const end = current.indexOf(endMarker);
  if (start < 0 || end < 0 || end < start) {
    throw new Error(
      `${path.relative(root, file)} is missing provider catalog markers`
    );
  }
  const next = `${current.slice(0, start + startMarker.length)}\n${content}\n${current.slice(end)}`;
  writeOrCheck(file, next);
}

function writeOrCheck(file, content) {
  if (check) {
    const current = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "";
    if (normalizeLineEndings(current) !== normalizeLineEndings(content)) {
      throw new Error(
        `${path.relative(root, file)} is out of date. Run pnpm provider:catalog:generate.`
      );
    }
    return;
  }
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content);
}

function normalizeLineEndings(value) {
  return value.replace(/\r\n/g, "\n");
}

const providers = loadCatalog();
writeOrCheck(tsOut, await renderTs(providers));
writeOrCheck(rustOut, renderRust(providers));
replaceBetweenMarkers(
  readmeOut,
  "<!-- PROVIDER_CATALOG_TABLE:START -->",
  "<!-- PROVIDER_CATALOG_TABLE:END -->",
  renderProviderTable(providers, "en")
);
replaceBetweenMarkers(
  readmeZhOut,
  "<!-- PROVIDER_CATALOG_TABLE:START -->",
  "<!-- PROVIDER_CATALOG_TABLE:END -->",
  renderProviderTable(providers, "zh")
);

if (!check) {
  console.log("Generated provider catalog:");
  console.log(`  - ${path.relative(root, tsOut)}`);
  console.log(`  - ${path.relative(root, rustOut)}`);
  console.log(`  - ${path.relative(root, readmeOut)}`);
  console.log(`  - ${path.relative(root, readmeZhOut)}`);
}
