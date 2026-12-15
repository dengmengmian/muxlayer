import { useEffect } from "react";
import { useNavigate } from "react-router-dom";
import { Button, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { isConnected, useClients, type Client } from "@/store/clients";

const namesOf = (clients: Client[], locale: string) =>
  clients
    .map(({ entry }) => entry.display_name)
    .join(locale === "zh" ? "、" : ", ");

/// 改端口、重置令牌之前：说清楚哪些已接入的工具会因此连不上。
export function ClientImpact() {
  const { t, locale } = useI18n();
  const clients = useClients((s) => s.value);
  const error = useClients((s) => s.error);
  const connected = (clients ?? []).filter(({ status }) => isConnected(status));
  const isUnknown = !clients || error !== null;
  return (
    <>
      <p>
        {isUnknown
          ? t("impact.unknown")
          : connected.length > 0
            ? t("impact.clients", { names: namesOf(connected, locale) })
            : t("impact.none")}
      </p>
      <p>{t("impact.manual")}</p>
    </>
  );
}

/// 改完之后：哪些工具的配置真的过期了，带用户去更新。按磁盘上的实际配置判断。
export function StaleClients({ kind }: { kind: "address" | "token" }) {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const clients = useClients((s) => s.value);
  const refresh = useClients((s) => s.refresh);
  useEffect(() => {
    void refresh();
  }, [refresh]);
  const stale = (clients ?? []).filter(
    ({ status }) => status.state === `stale_${kind}`
  );
  if (stale.length === 0) return null;
  // 只有一个就直接打开它，不用到首页再找一次。
  const target =
    stale.length === 1
      ? `/?client=${encodeURIComponent(stale[0].entry.id)}`
      : "/?clients=1";
  return (
    <div className="mb-5">
      <Notice
        tone="warn"
        action={
          <Button onClick={() => navigate(target)}>{t("impact.fix")}</Button>
        }
      >
        {t(`impact.stale_${kind}`, { names: namesOf(stale, locale) })}
      </Notice>
    </div>
  );
}
