import { RefreshCw } from "lucide-react";
import { Button, Notice } from "@/components/ui";
import { formatDateTime } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";

export function useSnapshotReadiness() {
  const scan = useCleanup((s) => s.scan);
  const scanning = useCleanup((s) => s.status?.state === "running");
  const refreshing = useCleanup((s) => s.refreshing);
  const snapshotUsable =
    !!scan && !scan.historical && !scan.stale && !refreshing && !scanning;
  return {
    scan,
    scanning,
    refreshing,
    snapshotUsable,
    stale: scan?.stale === true,
    historical: scan?.historical === true,
  };
}

export function SnapshotNotice({
  showRescan = true,
}: {
  showRescan?: boolean;
}) {
  const { t, locale } = useI18n();
  const { scan, scanning, refreshing } = useSnapshotReadiness();
  const startScan = useCleanup((s) => s.startScan);
  if (!scan || (!scan.stale && !scan.historical)) return null;
  return (
    <Notice
      tone="warn"
      action={
        showRescan ? (
          <Button
            kind="primary"
            busy={scanning}
            disabled={scanning || !!refreshing}
            onClick={() => void startScan()}
          >
            <RefreshCw className="size-3.5" />
            {t("cleanup.refresh")}
          </Button>
        ) : undefined
      }
    >
      {scan.stale
        ? t("cleanup.snapshot.stale")
        : t("cleanup.snapshot.historical", {
            time: formatDateTime(scan.createdAtMs, locale),
          })}
    </Notice>
  );
}
