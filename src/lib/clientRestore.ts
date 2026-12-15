import * as api from "@/lib/api";
import type { ClientChangeRequest } from "@/lib/bindings";

/// 把一个工具的配置恢复到某份备份。先取指纹再写，期间被别的程序改过就不覆盖。
export async function restoreClientHistory(historyId: string): Promise<void> {
  const request: ClientChangeRequest = {
    kind: "restore",
    history_id: historyId,
  };
  const { fingerprint } = await api.previewClientChange(request);
  await api.executeClientChange(request, fingerprint);
}
