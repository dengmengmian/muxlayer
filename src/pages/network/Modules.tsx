import { useState } from "react";
import {
  Button,
  Dialog,
  LoadFailed,
  Loading,
  Notice,
  Switch,
  Tag,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type { ModuleCapabilities, ModulePreviewView } from "@/types/network";
import { Empty, Panel, useResource, useSubmit } from "./shared";

const loadModules = () => networkApi.moduleView();

export function Modules() {
  const { t } = useI18n();
  const res = useResource(loadModules, 3000);
  const submit = useSubmit();
  const [text, setText] = useState("");
  const [preview, setPreview] = useState<ModulePreviewView | null>(null);
  const [pendingRemove, setPendingRemove] = useState<ModuleCapabilities | null>(
    null
  );

  if (res.loading && !res.data) return <Loading />;
  if (!res.data)
    return (
      <LoadFailed
        title={t("net.load_failed")}
        message={res.error ?? ""}
        busy={res.busy}
        onRetry={() => void res.refresh()}
      />
    );
  const data = res.data;

  const doPreview = async () => {
    setPreview(null);
    try {
      setPreview(await networkApi.modulePreview(text));
    } catch (reason) {
      void submit.run(() => Promise.reject(reason));
    }
  };

  const doImport = async () => {
    const ok = await submit.run(
      () => networkApi.moduleImport(text),
      t("net.modules.import_confirm")
    );
    if (ok) {
      setText("");
      setPreview(null);
      void res.refreshSilent();
    }
  };

  const toggleModule = (id: string, enabled: boolean) =>
    void submit
      .run(() => networkApi.moduleSetEnabled(id, enabled))
      .then(() => res.refreshSilent());

  const removeModule = async () => {
    if (!pendingRemove) return;
    const ok = await submit.run(
      () => networkApi.moduleRemove(pendingRemove.id),
      t("net.delete")
    );
    if (ok) {
      setPendingRemove(null);
      void res.refreshSilent();
    }
  };

  return (
    <div className="flex flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      <Panel
        title={t("net.modules.title")}
        hint={`${data.modules.length} installed · ${data.active} active`}
      >
        {data.modules.length === 0 ? (
          <Empty>{t("net.modules.empty")}</Empty>
        ) : (
          <div className="flex flex-col gap-2.5">
            {data.modules.map((module) => (
              <div
                key={module.id}
                className="flex flex-col gap-1.5 rounded-[10px] border border-border p-3"
              >
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-medium">{module.name}</span>
                  {module.active ? (
                    <Tag tone="live">{t("net.active")}</Tag>
                  ) : (
                    <Tag tone={module.enabled ? "warn" : "neutral"}>
                      {module.enabled ? t("net.enabled") : t("net.disabled")}
                    </Tag>
                  )}
                  <span className="flex-1" />
                  <Switch
                    label={`${t("net.modules.enable")} ${module.name}`}
                    checked={module.enabled}
                    onChange={(checked) => toggleModule(module.id, checked)}
                  />
                  <Button kind="ghost" onClick={() => setPendingRemove(module)}>
                    {t("net.modules.remove")}
                  </Button>
                </div>
                <div className="flex flex-wrap gap-x-3 gap-y-1 text-xs text-text-secondary">
                  <span>{module.hosts.join(", ") || "—"}</span>
                  <span>rules: {module.rules}</span>
                  <span>scripts: {module.scripts}</span>
                  <span>unsupported: {module.unsupported}</span>
                </div>
                {module.effective.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1.5 text-xs">
                    <span className="text-text-secondary">
                      {t("net.modules.capabilities")}:
                    </span>
                    {module.effective.map((cap) => (
                      <Tag key={cap} tone="live">
                        {cap}
                      </Tag>
                    ))}
                  </div>
                )}
                {module.preview_only.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1.5 text-xs">
                    <span className="text-text-secondary">
                      {t("net.modules.preview_only")}:
                    </span>
                    {module.preview_only.map((cap) => (
                      <Tag key={cap} tone="warn">
                        {cap}
                      </Tag>
                    ))}
                  </div>
                )}
                {module.external_resources.length > 0 && (
                  <div className="text-xs text-warning [overflow-wrap:anywhere]">
                    {t("net.modules.external")}:{" "}
                    {module.external_resources.join(", ")}
                  </div>
                )}
                <div className="flex flex-wrap gap-x-3 text-xs text-text-muted">
                  <span>
                    {t("net.modules.rule_status")}: {module.rule_status}
                  </span>
                  <span>
                    {t("net.modules.header_status")}: {module.header_status}
                  </span>
                  {module.error && (
                    <span className="text-error">{module.error}</span>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}
      </Panel>

      <Panel title={t("net.modules.import")}>
        <textarea
          aria-label={t("net.modules.import")}
          className="form-input min-h-[160px] font-mono text-xs"
          placeholder={
            "#!name=Example\n[Rule]\nDOMAIN-SUFFIX,example.com,DIRECT"
          }
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            setPreview(null);
          }}
        />
        <div className="flex flex-wrap gap-2">
          <Button
            busy={submit.busy}
            disabled={!text.trim()}
            onClick={() => void doPreview()}
          >
            {t("net.modules.preview")}
          </Button>
          <Button
            kind="primary"
            busy={submit.busy}
            disabled={!text.trim() || (preview !== null && !preview.can_enable)}
            onClick={() => void doImport()}
          >
            {t("net.modules.import_confirm")}
          </Button>
        </div>
        {preview && (
          <div className="flex flex-col gap-2 rounded-lg border border-border p-3 text-[13px]">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-medium">{preview.name}</span>
              <Tag tone={preview.can_enable ? "live" : "bad"}>
                {preview.can_enable
                  ? t("net.modules.enable")
                  : t("net.modules.blockers")}
              </Tag>
            </div>
            {preview.description && (
              <p className="text-xs text-text-secondary">
                {preview.description}
              </p>
            )}
            {preview.rule_lines.length > 0 && (
              <pre className="overflow-x-auto rounded-md bg-card-secondary p-2 font-mono text-[11px]">
                {preview.rule_lines.join("\n")}
              </pre>
            )}
            {preview.requested_hosts.length > 0 && (
              <div className="text-xs">
                hosts: {preview.requested_hosts.join(", ")}
              </div>
            )}
            {preview.unauthorized_hosts.length > 0 && (
              <Notice tone="warn">
                未授权域名（不会解密）: {preview.unauthorized_hosts.join(", ")}
              </Notice>
            )}
            {preview.script_previews.map((script, index) => (
              <div key={index} className="text-xs text-text-secondary">
                <span className="font-mono">{script.name}</span> ·{" "}
                {script.stage} ·{" "}
                {script.supported ? "supported" : "preview only"}
                {script.notes.length > 0 ? ` — ${script.notes.join("; ")}` : ""}
              </div>
            ))}
            {preview.unsupported.map((item, index) => (
              <div key={index} className="text-xs text-warning">
                L{item.line}: {item.reason} —{" "}
                <span className="font-mono">{item.text}</span>
              </div>
            ))}
            {preview.blockers.length > 0 && (
              <Notice tone="bad">{preview.blockers.join("; ")}</Notice>
            )}
            {preview.warnings.length > 0 && (
              <Notice tone="warn">{preview.warnings.join("; ")}</Notice>
            )}
            <div className="flex flex-wrap gap-x-3 text-xs text-text-secondary">
              <span>
                {t("net.modules.rule_status")}: {preview.rule_status}
              </span>
              <span>
                {t("net.modules.header_status")}: {preview.header_status}
              </span>
              <span>
                {t("net.modules.capabilities")}:{" "}
                {preview.effective.join(", ") || "—"}
              </span>
            </div>
          </div>
        )}
      </Panel>

      <Dialog
        open={pendingRemove !== null}
        title={t("net.modules.remove")}
        onClose={() => !submit.busy && setPendingRemove(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setPendingRemove(null)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="danger-solid"
              busy={submit.busy}
              onClick={() => void removeModule()}
            >
              {t("net.delete")}
            </Button>
          </>
        }
      >
        <p>{pendingRemove?.name}</p>
      </Dialog>
    </div>
  );
}
