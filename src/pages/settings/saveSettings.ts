import * as api from "@/lib/api";
import { useGatewaySettings } from "@/store/global";
import type { UpdateGatewaySettingsInput } from "@/types/gateway";

let queue: Promise<unknown> = Promise.resolve();

/// 所有设置共用一条保存队列。后端每次返回整份设置，并发保存时先发后到的那份会把新值盖回去。
export function saveSettings(
  patch: UpdateGatewaySettingsInput
): Promise<api.GatewaySettings> {
  const save = queue.then(async () => {
    const saved = await api.updateGatewaySettings(patch);
    const store = useGatewaySettings.getState();
    useGatewaySettings.setState({ value: saved, error: null });
    // 保存前就发出的读取会带着旧值回来，再读一次盖过它。
    if (store.loading) void store.refetch();
    return saved;
  });
  queue = save.catch(() => {});
  return save;
}
