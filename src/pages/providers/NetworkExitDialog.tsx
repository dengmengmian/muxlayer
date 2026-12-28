import { useState } from "react";
import { Button, Dialog, Loading, Notice, Switch } from "@/components/ui";
import { getGatewaySettings } from "@/lib/api";
import type { ProviderView } from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";
import { networkApi } from "@/lib/networkApi";
import type { Profile, Target } from "@/types/network";
import {
  configGroups,
  configNodes,
  TargetSelect,
  useResource,
  useSubmit,
} from "../network/shared";

function upstreamHost(address: string) {
  try {
    const url = new URL(address);
    const host = url.hostname.toLowerCase().replace(/\.$/, "");
    if (
      !["https:", "http:"].includes(url.protocol) ||
      !host.includes(".") ||
      host.endsWith(".localhost") ||
      host.endsWith(".local") ||
      /^[0-9.]+$/.test(host) ||
      host.includes(":")
    )
      return null;
    return host;
  } catch {
    return null;
  }
}

async function loadExit() {
  const [profile, settings] = await Promise.all([
    networkApi.getActiveProfile(),
    getGatewaySettings(),
  ]);
  return { profile, settings };
}

export function NetworkExitDialog({
  provider,
  onClose,
}: {
  provider: ProviderView;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const res = useResource(loadExit);
  const submit = useSubmit();
  const [draft, setDraft] = useState<Profile | null>(null);
  const profile = draft ?? res.data?.profile;
  const routing = profile?.ai_routing;
  const addresses = [
    provider.base_url,
    provider.anthropic_base_url,
    provider.responses_base_url,
  ]
    .filter((value): value is string => !!value?.trim())
    .map(upstreamHost);
  const current = new Set(
    addresses.filter((value): value is string => value !== null)
  );
  const hosts = new Set(current);
  for (const route of routing?.providers ?? []) {
    if (route.provider_id === provider.id) hosts.add(route.host);
  }
  const setExit = (host: string, target?: Target) => {
    if (!profile || !routing) return;
    const providers = routing.providers.filter((item) => item.host !== host);
    if (target) providers.push({ host, provider_id: provider.id, target });
    setDraft({ ...profile, ai_routing: { ...routing, providers } });
  };
  const settings = res.data?.settings;
  return (
    <Dialog
      open
      title={t("net.ai.exit")}
      locked={submit.busy}
      onClose={onClose}
      footer={
        <Button
          kind="primary"
          busy={submit.busy}
          disabled={!draft || !!res.error}
          onClick={async () => {
            if (
              draft &&
              (await submit.run(() => networkApi.saveProfile(draft)))
            )
              onClose();
          }}
        >
          {t("net.save")}
        </Button>
      }
    >
      {res.error ? (
        <Notice
          tone="bad"
          action={
            <Button onClick={() => void res.refresh()}>{t("ui.retry")}</Button>
          }
        >
          {res.error}
        </Notice>
      ) : !profile || !routing ? (
        <Loading />
      ) : (
        <div className="flex flex-col gap-3 text-[13px]">
          <div className="flex items-center gap-2">
            <Switch
              label={t("net.ai.enable")}
              checked={routing.enabled}
              onChange={(enabled) =>
                setDraft({ ...profile, ai_routing: { ...routing, enabled } })
              }
            />
            {t("net.ai.enable")}
          </div>
          <p className="text-xs text-text-secondary">
            {profile.name} · {t("net.ai.scope")}
          </p>
          {settings?.outbound_proxy_enabled &&
            settings.outbound_proxy_url?.trim() && (
              <Notice tone="warn">{t("net.ai.legacy")}</Notice>
            )}
          <Notice>
            {t(routing.enabled ? "net.ai.requires_proxy" : "net.ai.disabled")}
          </Notice>
          {addresses.includes(null) && (
            <Notice>{t("net.ai.unsupported")}</Notice>
          )}
          {[...hosts].map((host) => {
            const route = routing.providers.find((item) => item.host === host);
            return (
              <div key={host} className="flex flex-col gap-1">
                <span className="break-all font-mono text-xs">{host}</span>
                {!current.has(host) && (
                  <Notice tone="warn">{t("net.ai.stale")}</Notice>
                )}
                <TargetSelect
                  label={host}
                  nodes={configNodes(profile.nodes)}
                  groups={configGroups(profile.groups)}
                  value={route?.target}
                  onChange={(target) => setExit(host, target)}
                  onInherit={() => setExit(host)}
                />
              </div>
            );
          })}
        </div>
      )}
    </Dialog>
  );
}
