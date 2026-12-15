import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog, Field, Notice, Segmented } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useLines } from "@/store/lines";
import type {
  LineStatus,
  RouteTemplateInput,
  RouteTemplatePreview,
} from "@/lib/bindings";
import { useLineText } from "./useLineText";

type TemplateId = "task_split" | "local_cloud";
type Role = "main" | "think" | "background";
const NO_LINES: LineStatus[] = [];
const ROLES: Role[] = ["main", "think", "background"];

/// 先看影响再套用。默认只动当前这条线路，其他线路要用户自己勾。
export function TemplateDialog({
  profileId,
  providers,
  onClose,
  onApplied,
}: {
  profileId: string;
  providers: { id: string; name: string }[];
  onClose: () => void;
  onApplied: () => void;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const lines = useLines((s) => s.value?.lines) ?? NO_LINES;
  const [templateId, setTemplateId] = useState<TemplateId>("task_split");
  // undefined = 用户没选过，跟随后端的建议；null = 明确不要。
  const [picked, setPicked] = useState<Partial<Record<Role, string | null>>>(
    {}
  );
  const [isForAll, setForAll] = useState(false);
  const [preview, setPreview] = useState<RouteTemplatePreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const suggestedMain =
    preview?.roles.find((r) => r.role === "main")?.provider_id ?? null;
  const suggested = (role: Role) =>
    preview?.roles.find((r) => r.role === role)?.provider_id ?? null;
  const valueOf = (role: Role) =>
    picked[role] === undefined ? suggested(role) : picked[role];

  const input: RouteTemplateInput = {
    template_id: templateId,
    profile_id: profileId,
    main_provider_id: picked.main ?? null,
    // 后端把空当成「用你的建议」，要「和主对话一样」得明确传主对话那家。
    think_provider_id:
      picked.think === null
        ? (picked.main ?? suggestedMain)
        : (picked.think ?? null),
    background_provider_id: picked.background ?? null,
    apply_to_all_defaults: isForAll,
  };
  const query = JSON.stringify(input);
  useEffect(() => {
    let isCurrent = true;
    api
      .previewRouteTemplate(JSON.parse(query) as RouteTemplateInput)
      .then((next) => {
        if (!isCurrent) return;
        setPreview(next);
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [query]);

  const names =
    preview?.profile_ids.map((id) => {
      const profile = lines.find((line) => line.profile.id === id)?.profile;
      return profile ? lineName(profile.input_protocol) : id;
    }) ?? [];

  const apply = async () => {
    if (!preview?.can_apply || busy) return;
    setBusy(true);
    setError(null);
    try {
      await api.applyRouteTemplate({
        ...input,
        main_provider_id: valueOf("main"),
        background_provider_id: valueOf("background"),
        expected_versions: preview.versions,
      });
      toast("success", t("tpl.applied"));
      onApplied();
    } catch (reason) {
      const { code, message } = reason as api.AppError;
      const isConflict = code === "ROUTE_PROFILE_VERSION_CONFLICT";
      setError(isConflict ? t("lines.conflict") : message);
      if (isConflict) {
        setPreview(await api.previewRouteTemplate(input).catch(() => null));
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      title={t("tpl.title")}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={busy}
            disabled={!preview?.can_apply}
            onClick={() => void apply()}
          >
            {t("tpl.apply")}
          </Button>
        </>
      }
    >
      <Segmented
        label={t("tpl.kind")}
        value={templateId}
        options={[
          ["task_split", t("tpl.task_split")],
          ["local_cloud", t("tpl.local_cloud")],
        ]}
        onChange={(next) => {
          setTemplateId(next);
          setPicked({});
        }}
      />
      <p className="text-text-secondary">{t(`tpl.${templateId}_body`)}</p>
      {ROLES.map((role) => (
        <Field key={role} label={t(`tpl.${role}`)}>
          {({ id }) => (
            <select
              id={id}
              className="form-input min-w-0 flex-1"
              value={valueOf(role) ?? ""}
              onChange={(event) =>
                setPicked({ ...picked, [role]: event.target.value || null })
              }
            >
              <option value="" disabled={role !== "think"}>
                {t(role === "think" ? "tpl.think_none" : "tpl.choose")}
              </option>
              {providers.map((provider) => (
                <option key={provider.id} value={provider.id}>
                  {provider.name}
                </option>
              ))}
            </select>
          )}
        </Field>
      ))}
      <label className="flex items-center gap-2">
        <input
          type="checkbox"
          checked={isForAll}
          onChange={(event) => setForAll(event.target.checked)}
        />
        {t("tpl.all")}
      </label>
      {names.length > 0 && (
        <Notice>{t("tpl.replaces", { names: names.join("、") })}</Notice>
      )}
      {preview?.warnings.map((code) => (
        <p
          key={code}
          className={preview.can_apply ? "text-text-secondary" : "text-error"}
        >
          {t(`tpl.warn.${code}`, code)}
        </p>
      ))}
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
