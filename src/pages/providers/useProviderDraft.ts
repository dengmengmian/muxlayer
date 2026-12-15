import { useState } from "react";
import * as api from "@/lib/api";
import { useProviders } from "@/store/global";
import type { ProviderView } from "@/lib/bindings";
import {
  changedFields,
  readProvider,
  rebase,
  toUpdate,
  validate,
  withKeys,
  type ProviderDraft,
} from "./model";

/// 保存返回的就是最新内容，直接放进列表，不等下一次读取。
export function replaceProvider(updated: ProviderView) {
  useProviders.setState((state) => ({
    items: state.items.map((item) => (item.id === updated.id ? updated : item)),
  }));
}

export function useProviderDraft(provider: ProviderView) {
  const [seen, setSeen] = useState(provider);
  const [base, setBase] = useState(() => readProvider(provider).draft);
  const [draft, setDraft] = useState(base);
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);
  const [isLoadingKeys, setLoadingKeys] = useState(false);
  const [keysError, setKeysError] = useState<string | null>(null);

  if (seen !== provider) {
    const next = readProvider(provider).draft;
    // 密钥没变就继续用已经读出来的；变了就收起，要看再重新读。
    if (seen.masked_api_key === provider.masked_api_key) next.keys = base.keys;
    setSeen(provider);
    setBase(next);
    setDraft(rebase(draft, base, next));
  }

  const { unreadable } = readProvider(provider);
  const errors = validate(draft);
  const isDirty = changedFields(draft, base).length > 0;

  const loadKeys = async () => {
    setLoadingKeys(true);
    setKeysError(null);
    try {
      const keys = await api.getProviderKeys(provider.id);
      const loaded = keys.length > 0 ? keys : [""];
      setBase((current) => ({ ...current, keys: loaded }));
      setDraft((current) => ({ ...current, keys: loaded }));
    } catch (reason) {
      setKeysError((reason as api.AppError).message);
    } finally {
      setLoadingKeys(false);
    }
  };

  const save = async (): Promise<boolean> => {
    if (isSaving || Object.keys(errors).length > 0) return false;
    setSaving(true);
    setError(null);
    try {
      const updated = await api.updateProvider(
        provider.id,
        toUpdate(draft, base)
      );
      setBase(draft);
      replaceProvider(updated);
      return true;
    } catch (reason) {
      setError((reason as api.AppError).message);
      return false;
    } finally {
      setSaving(false);
    }
  };

  return {
    draft,
    errors,
    unreadable,
    error,
    isDirty,
    isSaving,
    save,
    change: (patch: Partial<ProviderDraft>) =>
      setDraft((current) => ({ ...current, ...patch })),
    update: (next: (current: ProviderDraft) => ProviderDraft) => setDraft(next),
    discard: () => {
      setDraft(base);
      setError(null);
    },
    keys: {
      isLoading: isLoadingKeys,
      error: keysError,
      load: loadKeys,
      change: (keys: string[]) =>
        setDraft((current) => withKeys(current, keys)),
    },
  };
}

export type ProviderDraftState = ReturnType<typeof useProviderDraft>;
