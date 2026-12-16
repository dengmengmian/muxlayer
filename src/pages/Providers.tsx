import { useEffect, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { Blank, Button, LoadFailed, Loading, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useLines } from "@/store/lines";
import { useProviders } from "@/store/global";
import { AddProviderDialog } from "./providers/AddProviderDialog";
import { ProviderDoc } from "./providers/ProviderDoc";
import { ProviderList } from "./providers/ProviderList";
import { SpeedtestDialog } from "./providers/SpeedtestDialog";
import { useConnectionTests } from "./providers/useConnectionTests";
import { useCoolingIds } from "./providers/useCoolingIds";

/// 左边选供应商，右边看和改。选中项记在 ?id=，?new=1 打开新增。
export function Providers() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const { items, loading, error, refetch } = useProviders();
  const refreshLines = useLines((s) => s.refresh);
  const [hasLoaded, setLoaded] = useState(items.length > 0);
  const [isSpeedtestOpen, setSpeedtestOpen] = useState(false);
  const [addTab, setAddTab] = useState<"key" | "local">("key");
  const connection = useConnectionTests();
  const coolingIds = useCoolingIds();

  useEffect(() => {
    void refetch().then(() => setLoaded(true));
    void refreshLines();
  }, [refetch, refreshLines]);

  const id = params.get("id");
  const isAdding = params.has("new");
  const selected = id ? items.find((item) => item.id === id) : items[0];

  const openAdd = () => {
    setAddTab("key");
    setParams(id ? { id, new: "1" } : { new: "1" });
  };
  const openLocalDiscover = () => {
    setAddTab("local");
    setParams(id ? { id, new: "1" } : { new: "1" });
  };
  const closeAdd = () => setParams(id ? { id } : {}, { replace: true });

  if (!hasLoaded) return <Loading />;
  if (error && items.length === 0) {
    return (
      <LoadFailed
        message={error}
        busy={loading}
        onRetry={() => void refetch()}
      />
    );
  }

  const addDialog = isAdding && (
    <AddProviderDialog
      takenNames={items.map((item) => item.name)}
      initialTab={addTab}
      onClose={closeAdd}
      onCreated={async (created) => {
        // 先让列表里有它，再跳过去；先关弹窗，免得跳转被未保存提醒拦下时弹窗还开着。
        await refetch();
        closeAdd();
        navigate(`/providers?id=${encodeURIComponent(created.id)}`, {
          replace: true,
        });
        void connection.run(created.id);
      }}
    />
  );

  if (items.length === 0) {
    return (
      <>
        <Blank
          title={t("prov.empty")}
          actions={
            <Button kind="primary" onClick={openAdd}>
              {t("prov.add")}
            </Button>
          }
        >
          {t("prov.empty_note")}
        </Blank>
        {addDialog}
      </>
    );
  }

  return (
    <div className="flex h-full min-w-0">
      <ProviderList
        items={items}
        coolingIds={coolingIds}
        selectedId={selected?.id ?? null}
        onSelect={(next) => setParams({ id: next })}
        onAdd={openAdd}
        onLocalDiscover={openLocalDiscover}
        onSpeedtest={() => setSpeedtestOpen(true)}
      />
      <div className="flex min-w-0 flex-1 flex-col">
        {error && (
          <div className="px-6 pt-3">
            <Notice
              tone="warn"
              action={
                <Button busy={loading} onClick={() => void refetch()}>
                  {t("ui.retry")}
                </Button>
              }
            >
              {t("prov.stale", { error })}
            </Notice>
          </div>
        )}
        {selected ? (
          <ProviderDoc
            key={selected.id}
            provider={selected}
            test={connection.tests[selected.id] ?? null}
            onTest={() => void connection.run(selected.id)}
            onForgetTest={() => connection.clear(selected.id)}
            onDeleted={() => setParams({}, { replace: true })}
          />
        ) : (
          <Blank title={t("prov.missing")}>{t("prov.missing_note")}</Blank>
        )}
      </div>
      {addDialog}
      {isSpeedtestOpen && (
        <SpeedtestDialog onClose={() => setSpeedtestOpen(false)} />
      )}
    </div>
  );
}
