import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/lib/api";
import { usePolling } from "@/lib/usePolling";

const POLL_INTERVAL = 15_000;
const FILE_CHANGED = "INSTRUCTIONS_CHANGED";

export type SaveResult = "saved" | "conflict";

/// 一份指令文件：编辑基于哪个版本、写到哪了、磁盘上有没有被别人改过。
export function useInstructionsFile(scope: api.InstructionsScope) {
  const [base, setBase] = useState<api.InstructionsStatus | null>(null);
  const [draft, setDraft] = useState("");
  const [newer, setNewer] = useState<api.InstructionsStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);
  const isDirty = base !== null && draft !== base.content;

  // 轮询回来时要看的是当时的最新编辑状态，不是发起那一刻的。
  const current = useRef({ base, isDirty });
  useEffect(() => {
    current.current = { base, isDirty };
  });
  const latest = useRef(0);

  const adopt = useCallback((status: api.InstructionsStatus) => {
    latest.current += 1;
    setBase(status);
    setDraft(status.content);
    setNewer(null);
    setError(null);
  }, []);

  const load = useCallback(async () => {
    const mine = ++latest.current;
    try {
      const status = await api.readGlobalInstructions(scope);
      if (mine !== latest.current) return;
      const now = current.current;
      if (!now.isDirty) return adopt(status);
      const isSame = status.fingerprint === now.base?.fingerprint;
      setNewer(isSame ? null : status);
      setError(null);
    } catch (reason) {
      if (mine === latest.current) setError((reason as api.AppError).message);
    }
  }, [scope, adopt]);
  useEffect(() => {
    void load();
  }, [load]);
  usePolling(load, POLL_INTERVAL);

  /// `over` 是用户看过差异后决定要覆盖的那个版本。
  const save = async (
    over?: api.InstructionsStatus
  ): Promise<SaveResult | null> => {
    const target = over ?? base;
    if (!target || isSaving) return null;
    setSaving(true);
    // 保存期间回来的轮询是旧内容，作废。
    latest.current += 1;
    try {
      adopt(
        await api.writeGlobalInstructions(scope, draft, target.fingerprint)
      );
      return "saved";
    } catch (reason) {
      if ((reason as api.AppError).code !== FILE_CHANGED) throw reason;
      setNewer(await api.readGlobalInstructions(scope));
      return "conflict";
    } finally {
      setSaving(false);
    }
  };

  return {
    base,
    draft,
    setDraft,
    newer,
    error,
    isDirty,
    isSaving,
    load,
    save,
    adopt,
  };
}
