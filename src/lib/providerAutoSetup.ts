import * as api from "@/lib/api";
import { normalizeModelsForProvider } from "@/lib/modelHeuristics";

export interface ProviderAutoSetupResult {
  models: string[];
  capabilitiesDetected: boolean;
}

export async function fetchDetectAndPersistProviderModels(
  providerId: string,
  providerType: string
): Promise<ProviderAutoSetupResult> {
  const fetchedModels = await api.fetchProviderModels(providerId);
  const models = normalizeModelsForProvider(providerType, fetchedModels);
  if (!models.length) {
    return { models, capabilitiesDetected: false };
  }

  const seeded = await api
    .seedModelCapabilities(providerType, models)
    .catch(() => null);

  // Background model discovery enriches the catalog and capabilities only.
  // The user's manually chosen default/reasoning model stays untouched.
  await api.updateProvider(providerId, {
    supported_models: JSON.stringify(models),
    ...(seeded ? { model_capabilities: JSON.stringify(seeded) } : {}),
  });

  return { models, capabilitiesDetected: !!seeded };
}
