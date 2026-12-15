import { useEffect, useMemo, useState } from "react";
import { useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import { Blank, Button, Loading } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useDebouncedValue } from "@/lib/useDebouncedValue";
import type { LiveSessionView, SessionListItem } from "@/lib/bindings";
import {
  CODELEVELER,
  identityFromParams,
  paramsForIdentity,
  placeholderItem,
  sessionKey,
  type SessionIdentity,
} from "./sessions/model";
import { NewSessionDialog } from "./sessions/NewSessionDialog";
import { SessionList } from "./sessions/SessionList";
import { SessionView } from "./sessions/SessionView";
import { SocketDialog } from "./sessions/SocketDialog";
import { useSessionList, type SessionFilters } from "./sessions/useSessionList";

const PANEL_KEY = "muxlayer_session_panel";
const WIDE_QUERY = "(min-width: 1200px)";
const SEARCH_DELAY_MS = 300;

function initialPanel(): boolean {
  const saved = localStorage.getItem(PANEL_KEY);
  if (saved !== null) return saved === "1";
  return window.matchMedia?.(WIDE_QUERY).matches ?? false;
}

/// 会话。CodeLeveler 的可以接着操作，Codex 和 Claude Code 的只看历史。
/// 选中哪一个写在网址里（?agent= &id= &ns=）。
export function Sessions() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const [filters, setFilters] = useState<SessionFilters>({
    agent: "",
    project: "",
    search: "",
  });
  const search = useDebouncedValue(filters.search, SEARCH_DELAY_MS);
  const data = useSessionList({ ...filters, search });
  const [isPanelOpen, setPanelOpen] = useState(initialPanel);
  const [dialog, setDialog] = useState<"new" | "socket" | null>(null);
  const [created, setCreated] = useState<SessionListItem | null>(null);

  const identity = identityFromParams(params);
  const selected = useSelectedItem(identity, data.groups, created);
  const select = (session: SessionIdentity) =>
    setParams(paramsForIdentity(session));

  const changePanel = (isOpen: boolean) => {
    setPanelOpen(isOpen);
    localStorage.setItem(PANEL_KEY, isOpen ? "1" : "0");
  };
  const onCreated = (view: LiveSessionView, instruction: string) => {
    setCreated(
      placeholderItem(view, {
        title: view.goal || instruction,
        project: view.project,
        cwd: view.project,
        capabilities: view.capabilities,
      })
    );
    setDialog(null);
    select(view);
    void data.rescan();
  };

  const { list, groups } = data;
  const isFiltered = Boolean(filters.agent || filters.project || search);
  const isEmpty =
    list !== null &&
    groups !== null &&
    !isFiltered &&
    !data.isScanning &&
    list.items.length === 0 &&
    groups.waiting.length === 0 &&
    list.sourceErrors.every((source) => source.availability === "absent");
  const defaultWorkspace =
    selected?.project || filters.project || data.projects[0] || "";

  return (
    <div className="flex h-full min-w-0">
      <SessionList
        data={data}
        filters={filters}
        onFilter={(next) => setFilters((current) => ({ ...current, ...next }))}
        selectedKey={identity && sessionKey(identity)}
        onSelect={select}
        onCreate={() => setDialog("new")}
      />
      {selected ? (
        <SessionView
          key={sessionKey(selected)}
          item={selected}
          isPanelOpen={isPanelOpen}
          onPanelChange={changePanel}
          onConnectionSettings={() => setDialog("socket")}
        />
      ) : (
        <div className="min-w-0 flex-1">
          {identity?.native_session_id ? (
            <Loading />
          ) : (
            <Blank
              title={t(isEmpty ? "sess.empty_title" : "sess.pick")}
              actions={
                <Button onClick={() => setDialog("new")}>
                  {t("sess.new")}
                </Button>
              }
            >
              {t(isEmpty ? "sess.empty_body" : "sess.pick_body")}
            </Blank>
          )}
        </div>
      )}
      {dialog === "new" && (
        <NewSessionDialog
          projects={data.projects}
          initialWorkspace={defaultWorkspace}
          onClose={() => setDialog(null)}
          onCreated={onCreated}
        />
      )}
      {dialog === "socket" && (
        <SocketDialog
          initialWorkspace={
            selected?.agent === CODELEVELER ? selected.project : ""
          }
          onClose={() => setDialog(null)}
          onSaved={() => void data.rescan()}
        />
      )}
    </div>
  );
}

/// 选中的会话优先用列表里的；不在已加载的几页里就单独取；还没进索引就用占位。
function useSelectedItem(
  identity: SessionIdentity | null,
  groups: ReturnType<typeof useSessionList>["groups"],
  created: SessionListItem | null
): SessionListItem | null {
  const key = identity && sessionKey(identity);
  const listed = useMemo(() => {
    if (!groups || !key) return null;
    const all = [...groups.waiting, ...groups.working, ...groups.history];
    return all.find((item) => sessionKey(item) === key) ?? null;
  }, [groups, key]);
  const [fetched, setFetched] = useState<SessionListItem | null>(null);
  const needsFetch = groups !== null && listed === null && identity !== null;
  const { agent = "", native_session_id = "", namespace = "" } = identity ?? {};

  useEffect(() => {
    if (!needsFetch) return;
    let isCurrent = true;
    const fallback = placeholderItem({ agent, native_session_id, namespace });
    api
      .sessionFind(agent, native_session_id, namespace)
      .catch(() => null)
      .then((item) => {
        if (isCurrent) setFetched(item ?? fallback);
      });
    return () => {
      isCurrent = false;
    };
  }, [needsFetch, agent, native_session_id, namespace]);

  if (!key) return null;
  if (listed) return listed;
  // 新建结果未知的那条，认领之后就没有可看的了。
  if (native_session_id === "") return null;
  if (fetched && sessionKey(fetched) === key && fetched.title) return fetched;
  if (created && sessionKey(created) === key) return created;
  return fetched && sessionKey(fetched) === key ? fetched : null;
}
