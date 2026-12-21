import { useState } from "react";
import { Link } from "react-router-dom";
import { CopyAction } from "@/components/common/CopyAction";
import {
  Button,
  Field,
  LoadFailed,
  Loading,
  Notice,
  Switch,
  Tag,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type { Profile } from "@/types/network";
import { Panel, useLocalize, useResource, useSubmit } from "./shared";

const loadMitm = () =>
  Promise.all([
    networkApi.httpsDebugView(),
    networkApi.getActiveProfile(),
  ]).then(([view, profile]) => ({ view, profile }));

interface CaptureForm {
  mitm_enabled: boolean;
  authorized_hosts: string;
  excluded_hosts: string;
  max_records: string;
  max_body_bytes: string;
}

function toForm(profile: Profile): CaptureForm {
  return {
    mitm_enabled: profile.capture.mitm_enabled,
    authorized_hosts: profile.capture.authorized_hosts.join("\n"),
    excluded_hosts: profile.capture.excluded_hosts.join("\n"),
    max_records: String(profile.capture.max_records),
    max_body_bytes: String(profile.capture.max_body_bytes),
  };
}

const lines = (text: string) =>
  text
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

export function Mitm() {
  const { t } = useI18n();
  const localize = useLocalize();
  const res = useResource(loadMitm, 3000);
  const submit = useSubmit();
  const [draft, setDraft] = useState<CaptureForm | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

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
  const { view, profile } = res.data;
  const form = draft ?? toForm(profile);

  const save = async () => {
    setFormError(null);
    const hosts = lines(form.authorized_hosts);
    if (form.mitm_enabled && hosts.length === 0) {
      setFormError(t("net.validation.mitm_no_hosts"));
      return;
    }
    if (hosts.some((h) => h.includes("*"))) {
      setFormError(t("net.validation.mitm_host_exact"));
      return;
    }
    const maxRecords = Number(form.max_records);
    const maxBody = Number(form.max_body_bytes);
    if (
      !Number.isInteger(maxRecords) ||
      !Number.isInteger(maxBody) ||
      maxRecords <= 0 ||
      maxBody <= 0
    ) {
      setFormError(t("net.validation.mitm_numbers"));
      return;
    }
    const next: Profile = {
      ...profile,
      capture: {
        ...profile.capture,
        mitm_enabled: form.mitm_enabled,
        authorized_hosts: hosts,
        excluded_hosts: lines(form.excluded_hosts),
        max_records: maxRecords,
        max_body_bytes: maxBody,
      },
    };
    const ok = await submit.run(
      () => networkApi.saveProfile(next),
      t("net.save")
    );
    if (ok) {
      setDraft(null);
      void res.refreshSilent();
    }
  };

  const generateCa = () =>
    void submit
      .run(() => networkApi.httpsDebugGenerateCa(), t("net.mitm.generate_ca"))
      .then(() => res.refreshSilent());
  const removeCa = () =>
    void submit
      .run(() => networkApi.httpsDebugRemoveCa(), t("net.mitm.remove_ca"))
      .then(() => res.refreshSilent());

  return (
    <div className="flex flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      <Notice tone="warn">{t("net.mitm.warning")}</Notice>

      <div className="grid grid-cols-[repeat(auto-fit,minmax(300px,1fr))] gap-4">
        <Panel
          title={t("net.mitm.ca")}
          actions={
            <Tag tone={view.ca_present ? "live" : "neutral"}>
              {view.ca_present
                ? t("net.mitm.ca_present")
                : t("net.mitm.ca_missing")}
            </Tag>
          }
        >
          {view.ca_present ? (
            <>
              <div className="flex items-center gap-2 text-[13px]">
                <span className="text-text-secondary">
                  {t("net.mitm.ca_fingerprint")}
                </span>
                <code className="min-w-0 flex-1 truncate font-mono text-xs">
                  {view.ca_fingerprint ?? "—"}
                </code>
              </div>
              {view.ca_cert_pem && (
                <div className="flex flex-col gap-1">
                  <div className="flex items-center gap-2">
                    <span className="flex-1 text-xs text-text-secondary">
                      {t("net.mitm.cert_pem")}
                    </span>
                    <CopyAction text={view.ca_cert_pem} label={t("net.copy")} />
                  </div>
                  <pre className="max-h-[160px] overflow-auto rounded-md bg-card-secondary p-2 font-mono text-[10px] leading-4">
                    {view.ca_cert_pem}
                  </pre>
                </div>
              )}
              <p className="text-xs text-text-secondary">
                {t("net.mitm.trust_note")}
              </p>
              <div>
                <Button kind="danger" busy={submit.busy} onClick={removeCa}>
                  {t("net.mitm.remove_ca")}
                </Button>
              </div>
            </>
          ) : (
            <>
              <p className="text-xs text-text-secondary">
                {t("net.mitm.trust_note")}
              </p>
              <div>
                <Button kind="primary" busy={submit.busy} onClick={generateCa}>
                  {t("net.mitm.generate_ca")}
                </Button>
              </div>
            </>
          )}
        </Panel>

        <Panel title={t("net.http.title")}>
          <div className="text-[13px]">
            {t("net.mitm.captured", {
              n: view.captured_requests,
              d: view.dropped_requests,
            })}
          </div>
          <div className="flex flex-wrap gap-2">
            <Link to="/network/http" className="btn">
              {t("net.connections.http")}
            </Link>
            <Button
              kind="ghost"
              busy={submit.busy}
              onClick={() =>
                void submit
                  .run(
                    () => networkApi.httpsDebugClearCapture(),
                    t("net.mitm.clear")
                  )
                  .then(() => res.refreshSilent())
              }
            >
              {t("net.mitm.clear")}
            </Button>
          </div>
          <ul className="flex flex-col gap-1 text-xs text-text-secondary">
            {view.limitations.map((item, index) => (
              <li key={index}>· {localize(item)}</li>
            ))}
          </ul>
          <p className="text-xs text-text-muted">
            {t("net.mitm.limitation_http2")}
          </p>
        </Panel>
      </div>

      <Panel
        title={t("net.mitm.title")}
        actions={
          <>
            {draft && (
              <Button kind="ghost" onClick={() => setDraft(null)}>
                {t("net.cancel")}
              </Button>
            )}
            <Button
              kind={draft ? "primary" : "default"}
              busy={submit.busy}
              disabled={!draft}
              onClick={() => void save()}
            >
              {t("net.mitm.save")}
            </Button>
          </>
        }
      >
        <div className="flex items-center gap-2">
          <Switch
            label={t("net.mitm.enable")}
            checked={form.mitm_enabled}
            onChange={(checked) => setDraft({ ...form, mitm_enabled: checked })}
          />
          <span>{t("net.mitm.enable")}</span>
        </div>
        <Field label={t("net.mitm.authorized_hosts")}>
          {({ id }) => (
            <textarea
              id={id}
              className="form-input min-h-[100px] font-mono text-xs"
              placeholder="api.example.com"
              value={form.authorized_hosts}
              onChange={(e) =>
                setDraft({ ...form, authorized_hosts: e.target.value })
              }
            />
          )}
        </Field>
        <Field label={t("net.mitm.excluded_hosts")}>
          {({ id }) => (
            <textarea
              id={id}
              className="form-input min-h-[80px] font-mono text-xs"
              value={form.excluded_hosts}
              onChange={(e) =>
                setDraft({ ...form, excluded_hosts: e.target.value })
              }
            />
          )}
        </Field>
        <div className="grid grid-cols-2 gap-3">
          <Field label={t("net.mitm.max_body")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input"
                inputMode="numeric"
                value={form.max_body_bytes}
                onChange={(e) =>
                  setDraft({ ...form, max_body_bytes: e.target.value })
                }
              />
            )}
          </Field>
          <Field label={t("net.mitm.max_records")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input"
                inputMode="numeric"
                value={form.max_records}
                onChange={(e) =>
                  setDraft({ ...form, max_records: e.target.value })
                }
              />
            )}
          </Field>
        </div>
        {view.settings.enabled !== profile.capture.mitm_enabled && (
          <Notice tone="warn">{t("net.mitm.draft_mismatch")}</Notice>
        )}
        {formError && <Notice tone="bad">{formError}</Notice>}
      </Panel>
    </div>
  );
}
