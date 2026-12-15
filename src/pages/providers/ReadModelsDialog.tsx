import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, LoadFailed, Loading, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { normalizeModelsForProvider } from "@/lib/modelHeuristics";
import type { ProviderView } from "@/lib/bindings";
import { keysValue } from "./model";
import type { ProviderDraftState } from "./useProviderDraft";

/// 用表单里现在的地址和密钥读一次，只给你挑，不写入任何东西。
export function ReadModelsDialog({
  provider,
  state,
  onClose,
}: {
  provider: ProviderView;
  state: ProviderDraftState;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { draft, update } = state;
  const [found, setFound] = useState<string[] | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [search, setSearch] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [isApplying, setApplying] = useState(false);
  const draftRef = useRef(draft);
  const turn = useRef(0);

  const read = useCallback(async () => {
    const form = draftRef.current;
    const mine = ++turn.current;
    setError(null);
    setFound(null);
    try {
      const models = await api.previewProviderModels({
        provider_id: provider.id,
        provider_type: form.type,
        base_url: form.baseUrl.trim(),
        api_key: keysValue(form.keys),
        extra_headers: form.headers.trim() || null,
        timeout_seconds: Number(form.timeout) || null,
        requires_api_key: form.requiresKey,
      });
      if (mine !== turn.current) return;
      const suggested =
        form.models.length > 0
          ? form.models
          : normalizeModelsForProvider(form.type, models);
      setFound(models);
      setPicked(new Set(suggested));
    } catch (reason) {
      if (mine === turn.current) setError((reason as api.AppError).message);
    }
  }, [provider.id]);

  useEffect(() => {
    void read();
    return () => {
      turn.current += 1;
    };
  }, [read]);

  const gone = draft.models.filter((model) => found && !found.includes(model));
  const all = [...(found ?? []), ...gone];
  const needle = search.trim().toLowerCase();
  const shown = all.filter((model) => model.toLowerCase().includes(needle));
  const toggle = (models: string[], isOn: boolean) => {
    const next = new Set(picked);
    models.forEach((model) => (isOn ? next.add(model) : next.delete(model)));
    setPicked(next);
  };

  const apply = async () => {
    const models = all.filter((model) => picked.has(model));
    const fresh = models.filter((model) => !draft.capabilities[model]);
    setApplying(true);
    setError(null);
    try {
      const seeded = fresh.length
        ? await api.seedModelCapabilities(draft.type, fresh)
        : {};
      const known = Object.entries(seeded).filter(([, value]) => value?.length);
      update((current) => ({
        ...current,
        models,
        capabilities: {
          ...current.capabilities,
          ...(Object.fromEntries(known) as Record<string, string[]>),
        },
      }));
      onClose();
    } catch (reason) {
      setError((reason as api.AppError).message);
      setApplying(false);
    }
  };

  const isDefaultMissing =
    found !== null && !found.includes(draft.defaultModel.trim());
  return (
    <Dialog
      open
      title={t("prov.read_title")}
      onClose={onClose}
      locked={isApplying}
      footer={
        found && (
          <>
            <Button onClick={onClose} disabled={isApplying}>
              {t("ui.cancel")}
            </Button>
            <Button
              kind="primary"
              busy={isApplying}
              onClick={() => void apply()}
            >
              {t("prov.read_apply", {
                n: all.filter((model) => picked.has(model)).length,
              })}
            </Button>
          </>
        )
      }
    >
      {!found && !error && <Loading className="px-0" />}
      {!found && error && (
        <LoadFailed
          title={t("prov.read_failed")}
          message={error}
          onRetry={() => void read()}
        />
      )}
      {found && (
        <>
          <p className="text-text-secondary">
            {t("prov.read_note", { n: found.length })}
          </p>
          {isDefaultMissing && (
            <Notice tone="warn">
              {t("prov.read_default_missing", { name: draft.defaultModel })}
            </Notice>
          )}
          {error && <Notice tone="bad">{error}</Notice>}
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="search"
              className="form-input min-w-40 flex-1"
              aria-label={t("prov.read_search")}
              placeholder={t("prov.read_search")}
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
            <Button onClick={() => toggle(shown, true)}>
              {t("prov.read_all")}
            </Button>
            <Button onClick={() => toggle(shown, false)}>
              {t("prov.read_none")}
            </Button>
          </div>
          <ul className="max-h-[40vh] overflow-y-auto">
            {shown.map((model) => (
              <li key={model}>
                <label className="flex items-center gap-2 rounded-md px-1.5 py-1 hover:bg-hover">
                  <input
                    type="checkbox"
                    checked={picked.has(model)}
                    onChange={(event) => toggle([model], event.target.checked)}
                  />
                  <code className="min-w-0 flex-1 font-mono text-xs [overflow-wrap:anywhere]">
                    {model}
                  </code>
                  {gone.includes(model) && (
                    <span className="text-xs text-warning">
                      {t("prov.read_gone")}
                    </span>
                  )}
                </label>
              </li>
            ))}
            {shown.length === 0 && (
              <li className="py-2 text-text-muted">{t("prov.no_match")}</li>
            )}
          </ul>
        </>
      )}
    </Dialog>
  );
}
