import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { api, isSshError } from "./api";
import { t } from "./copy";
import { errorText, formatBytes, formatTime } from "./format";
import type {
  LocalEntry,
  RemoteEntry,
  TransferEvent,
  WindowContext,
} from "./types";
import { Modal, PromptDialog } from "./ui";
import { useWindowSizeMemory } from "./useWindowSizeMemory";

interface PaneEntry {
  name: string;
  path: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  modified: number | null;
}

interface PaneState {
  path: string;
  home: string;
  entries: PaneEntry[];
  loading: boolean;
  error: string | null;
  selected: Set<string>;
  back: string[];
  forward: string[];
}

type TransferState =
  | "pending"
  | "running"
  | "paused"
  | "conflict"
  | "completed"
  | "failed"
  | "cancelled";

interface TransferTask {
  key: string;
  name: string;
  direction: "upload" | "download";
  localPath: string;
  remotePath: string;
  state: TransferState;
  transferred: number;
  total: number | null;
  sha256?: string;
  message?: string;
  transferId?: string;
  overwrite: boolean;
  lastTick?: number;
  lastBytes?: number;
  speed?: number;
}

type SortKey = "name" | "size" | "modified";

const MAX_BATCH = 5000;

function initialPane(): PaneState {
  return {
    path: "",
    home: "",
    entries: [],
    loading: true,
    error: null,
    selected: new Set(),
    back: [],
    forward: [],
  };
}

function normalizeLocal(entry: LocalEntry): PaneEntry {
  return {
    name: entry.name,
    path: entry.path,
    isDir: entry.is_dir,
    isSymlink: entry.is_symlink,
    size: entry.size,
    modified: entry.modified_seconds ? entry.modified_seconds * 1000 : null,
  };
}

function normalizeRemote(entry: RemoteEntry): PaneEntry {
  return {
    name: entry.name,
    path: entry.path,
    isDir: entry.is_dir,
    isSymlink: entry.is_symlink,
    size: entry.size,
    modified: entry.modified_seconds ? entry.modified_seconds * 1000 : null,
  };
}

function joinPath(parent: string, name: string): string {
  return parent.endsWith("/") ? `${parent}${name}` : `${parent}/${name}`;
}

function parentPath(path: string): string {
  if (path === "/") return "/";
  const trimmed = path.replace(/\/+$/, "");
  const index = trimmed.lastIndexOf("/");
  return index <= 0 ? "/" : trimmed.slice(0, index);
}

function pathName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

function sortEntries(entries: PaneEntry[], key: SortKey, ascending: boolean): PaneEntry[] {
  const direction = ascending ? 1 : -1;
  return [...entries].sort((left, right) => {
    if (left.isDir !== right.isDir) return left.isDir ? -1 : 1;
    if (key === "size") return (left.size - right.size) * direction;
    if (key === "modified") return ((left.modified ?? 0) - (right.modified ?? 0)) * direction;
    return left.name.localeCompare(right.name, undefined, { sensitivity: "base" }) * direction;
  });
}

function transferKey(): string {
  return `q${crypto.randomUUID().replace(/-/g, "")}`;
}

export function FilesWindow() {
  useWindowSizeMemory("meshvia.window.files.size");
  const copy = useMemo(
    () => t(localStorage.getItem("meshvia.lang") === "en" ? "en" : "zh"),
    [],
  );
  const [context, setContext] = useState<WindowContext | null>(null);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [fatal, setFatal] = useState<string | null>(null);
  const [local, setLocal] = useState<PaneState>(initialPane);
  const [remote, setRemote] = useState<PaneState>(initialPane);
  const [tasks, setTasks] = useState<TransferTask[]>([]);
  const [showHidden, setShowHidden] = useState(false);
  const [sort, setSort] = useState<{ key: SortKey; ascending: boolean }>({
    key: "name",
    ascending: true,
  });
  const [prompt, setPrompt] = useState<
    | { pane: "local" | "remote"; kind: "mkdir" }
    | { pane: "local" | "remote"; kind: "rename"; entry: PaneEntry }
    | null
  >(null);
  const [confirm, setConfirm] = useState<{ title: string; body: string; action: () => void } | null>(
    null,
  );
  const [dragOver, setDragOver] = useState<"local" | "remote" | null>(null);

  const tasksRef = useRef<TransferTask[]>([]);
  const runningRef = useRef(false);
  const sessionRef = useRef<string | null>(null);
  const uploadDroppedRef = useRef<(paths: string[]) => void>(() => undefined);

  const setTaskList = useCallback((update: (current: TransferTask[]) => TransferTask[]) => {
    const next = update(tasksRef.current);
    tasksRef.current = next;
    setTasks(next);
  }, []);

  const patchTask = useCallback(
    (key: string, patch: Partial<TransferTask>) => {
      setTaskList((current) =>
        current.map((task) => (task.key === key ? { ...task, ...patch } : task)),
      );
    },
    [setTaskList],
  );

  const findTaskByTransfer = useCallback((transferId: string) => {
    return tasksRef.current.find((task) => task.transferId === transferId);
  }, []);

  useEffect(() => {
    let disposed = false;
    api
      .windowContext()
      .then((next) => {
        if (!disposed) setContext(next);
      })
      .catch((failure) => {
        if (!disposed) setFatal(typeof failure === "string" ? failure : "无法读取窗口上下文");
      });
    return () => {
      disposed = true;
    };
  }, []);

  const loadLocal = useCallback(async (path: string | null) => {
    setLocal((current) => ({ ...current, loading: true, error: null }));
    try {
      const listing = await api.localList(path);
      setLocal((current) => ({
        ...current,
        path: listing.path,
        home: listing.home,
        entries: listing.entries.map(normalizeLocal),
        loading: false,
        error: null,
        selected: new Set(),
      }));
      localStorage.setItem("meshvia.files.localPath", listing.path);
    } catch (failure) {
      setLocal((current) => ({
        ...current,
        loading: false,
        error: typeof failure === "string" ? failure : errorText(failure, copy),
      }));
    }
  }, []);

  const loadRemote = useCallback(async (id: string, path: string) => {
    setRemote((current) => ({ ...current, loading: true, error: null }));
    try {
      const listing = await api.sftpList(id, path);
      setRemote((current) => ({
        ...current,
        path: listing.path,
        entries: listing.entries.map(normalizeRemote),
        loading: false,
        error: null,
        selected: new Set(),
      }));
    } catch (failure) {
      setRemote((current) => ({
        ...current,
        loading: false,
        error: typeof failure === "string" ? failure : errorText(failure, copy),
      }));
    }
  }, []);

  useEffect(() => {
    if (!context) return;
    let disposed = false;
    void (async () => {
      try {
        const sftp = await api.openSftp(context.deviceId);
        if (disposed) return;
        setSessionId(sftp.session_id);
        sessionRef.current = sftp.session_id;
        void api.registerWindowSession(sftp.session_id).catch(() => undefined);
        setRemote((current) => ({ ...current, home: sftp.home, path: sftp.home }));
        await loadRemote(sftp.session_id, sftp.home);
        const saved = localStorage.getItem("meshvia.files.localPath");
        await loadLocal(saved || null);
      } catch (failure) {
        if (disposed) return;
        setFatal(errorText(failure, copy));
      }
    })();
    return () => {
      disposed = true;
      const id = sessionRef.current;
      if (id) {
        for (const task of tasksRef.current) {
          if (task.transferId && (task.state === "running" || task.state === "pending")) {
            void api.sftpCancel(task.transferId).catch(() => undefined);
          }
        }
        void api.sftpClose(id).catch(() => undefined);
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [context?.deviceId]);

  useEffect(() => {
    let disposed = false;
    const unlisten = listen<{ transferId: string; event: TransferEvent }>(
      "meshvia://transfer-event",
      (event) => {
        if (disposed) return;
        const { transferId, event: payload } = event.payload;
        const task = findTaskByTransfer(transferId);
        if (!task) return;
        if (payload.type === "progress") {
          const now = Date.now();
          const elapsed = task.lastTick ? (now - task.lastTick) / 1000 : 0;
          const delta = task.lastBytes !== undefined ? payload.transferred - task.lastBytes : 0;
          patchTask(task.key, {
            state: "running",
            transferred: payload.transferred,
            total: payload.total,
            lastTick: now,
            lastBytes: payload.transferred,
            speed: elapsed > 0 ? delta / elapsed : task.speed,
          });
        } else if (payload.type === "completed") {
          patchTask(task.key, {
            state: "completed",
            transferred: payload.size,
            total: payload.size,
            sha256: payload.sha256,
            speed: undefined,
          });
          runningRef.current = false;
        } else if (payload.type === "failed") {
          patchTask(task.key, { state: "failed", message: payload.message, speed: undefined });
          runningRef.current = false;
        } else {
          if (task.state === "paused") {
            runningRef.current = false;
            return;
          }
          patchTask(task.key, { state: "cancelled", speed: undefined });
          runningRef.current = false;
        }
      },
    );
    return () => {
      disposed = true;
      void unlisten.then((stop) => stop());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [findTaskByTransfer, patchTask]);

  const startTask = useCallback(
    async (task: TransferTask) => {
      setTaskList((current) =>
        current.map((item) =>
          item.key === task.key ? { ...item, state: "running", message: undefined } : item,
        ),
      );
      runningRef.current = true;
      try {
        const session = sessionRef.current;
        if (!session) throw new Error("SFTP 会话尚未就绪");
        const id =
          task.direction === "upload"
            ? await api.sftpUpload(session, task.localPath, task.remotePath, task.overwrite)
            : await api.sftpDownload(session, task.remotePath, task.localPath, task.overwrite);
        patchTask(task.key, { transferId: id, state: "running" });
      } catch (failure) {
        runningRef.current = false;
        if (isSshError(failure) && failure.kind === "conflict") {
          patchTask(task.key, {
            state: "conflict",
            message: "目标已存在，请选择覆盖或跳过",
            speed: undefined,
          });
        } else {
          patchTask(task.key, {
            state: "failed",
            message: errorText(failure, copy),
            speed: undefined,
          });
        }
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [patchTask, setTaskList],
  );

  const pump = useCallback(async () => {
    if (runningRef.current) return;
    const next = tasksRef.current.find((task) => task.state === "pending");
    if (!next) return;
    await startTask(next);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [startTask]);

  useEffect(() => {
    void pump();
  }, [tasks, pump]);

  const addTasks = useCallback(
    (created: TransferTask[]) => {
      if (created.length === 0) return;
      setTaskList((current) => [...current, ...created]);
      window.setTimeout(() => void pump(), 0);
    },
    [pump, setTaskList],
  );

  const selectedEntries = (pane: PaneState) =>
    pane.entries.filter((entry) => pane.selected.has(entry.path));

  const expandLocal = async (
    entry: PaneEntry,
    remoteBase: string,
    out: TransferTask[],
    counter: { value: number },
  ) => {
    if (counter.value > MAX_BATCH) throw new Error("本次传输文件过多，请分批选择");
    if (!entry.isDir) {
      counter.value += 1;
      out.push({
        key: transferKey(),
        name: entry.name,
        direction: "upload",
        localPath: entry.path,
        remotePath: joinPath(remoteBase, entry.name),
        state: "pending",
        transferred: 0,
        total: entry.size,
        overwrite: false,
      });
      return;
    }
    const target = joinPath(remoteBase, entry.name);
    if (sessionId) {
      try {
        await api.sftpList(sessionId, target);
      } catch {
        await api.sftpMkdir(sessionId, target).catch(() => undefined);
      }
      const listing = await api.localList(entry.path);
      for (const child of listing.entries.map(normalizeLocal)) {
        await expandLocal(child, target, out, counter);
      }
    }
  };

  const expandRemote = async (
    id: string,
    entry: PaneEntry,
    localBase: string,
    out: TransferTask[],
    counter: { value: number },
  ) => {
    if (counter.value > MAX_BATCH) throw new Error("本次传输文件过多，请分批选择");
    if (!entry.isDir) {
      counter.value += 1;
      out.push({
        key: transferKey(),
        name: entry.name,
        direction: "download",
        localPath: joinPath(localBase, entry.name),
        remotePath: entry.path,
        state: "pending",
        transferred: 0,
        total: entry.size,
        overwrite: false,
      });
      return;
    }
    const target = joinPath(localBase, entry.name);
    await api.localMkdir(target).catch(() => undefined);
    const listing = await api.sftpList(id, entry.path);
    for (const child of listing.entries.map(normalizeRemote)) {
      await expandRemote(id, child, target, out, counter);
    }
  };

  const uploadSelection = async () => {
    const entries = selectedEntries(local);
    if (!sessionId || !entries.length) return;
    try {
      const out: TransferTask[] = [];
      const counter = { value: 0 };
      for (const entry of entries) {
        await expandLocal(entry, remote.path, out, counter);
      }
      addTasks(out);
    } catch (failure) {
      setConfirm({
        title: "无法开始传输",
        body: typeof failure === "string" ? failure : errorText(failure, copy),
        action: () => undefined,
      });
    }
  };

  const downloadSelection = async () => {
    const entries = selectedEntries(remote);
    if (!sessionId || !entries.length) return;
    try {
      const out: TransferTask[] = [];
      const counter = { value: 0 };
      for (const entry of entries) {
        await expandRemote(sessionId, entry, local.path, out, counter);
      }
      addTasks(out);
    } catch (failure) {
      setConfirm({
        title: "无法开始传输",
        body: typeof failure === "string" ? failure : errorText(failure, copy),
        action: () => undefined,
      });
    }
  };

  const uploadDropped = async (paths: string[]) => {
    if (!sessionId || paths.length === 0) return;
    try {
      const out: TransferTask[] = [];
      const counter = { value: 0 };
      for (const path of paths) {
        try {
          const listing = await api.localList(path);
          void listing;
          await expandLocal(
            {
              name: pathName(path),
              path,
              isDir: true,
              isSymlink: false,
              size: 0,
              modified: null,
            },
            remote.path,
            out,
            counter,
          );
        } catch {
          out.push({
            key: transferKey(),
            name: pathName(path),
            direction: "upload",
            localPath: path,
            remotePath: joinPath(remote.path, pathName(path)),
            state: "pending",
            transferred: 0,
            total: null,
            overwrite: false,
          });
          counter.value += 1;
        }
      }
      addTasks(out);
      setDragOver(null);
    } catch (failure) {
      setConfirm({
        title: "无法开始传输",
        body: typeof failure === "string" ? failure : errorText(failure, copy),
        action: () => undefined,
      });
    }
  };
  uploadDroppedRef.current = (paths) => void uploadDropped(paths);

  useEffect(() => {
    const win = getCurrentWindow();
    let stop: (() => void) | null = null;
    let disposed = false;
    void win
      .onDragDropEvent((event) => {
        if (disposed) return;
        if (event.payload.type === "enter" || event.payload.type === "over") {
          setDragOver("remote");
        } else if (event.payload.type === "leave") {
          setDragOver(null);
        } else if (event.payload.type === "drop") {
          setDragOver(null);
          uploadDroppedRef.current(event.payload.paths);
        }
      })
      .then((unlisten) => {
        if (disposed) unlisten();
        else stop = unlisten;
      });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  const runPaneAction = async (action: () => Promise<void>) => {
    try {
      await action();
    } catch (failure) {
      setConfirm({
        title: "操作失败",
        body: typeof failure === "string" ? failure : errorText(failure, copy),
        action: () => undefined,
      });
    }
  };

  const deleteSelection = (pane: "local" | "remote") => {
    const state = pane === "local" ? local : remote;
    const entries = selectedEntries(state);
    if (!entries.length || !sessionId) return;
    setConfirm({
      title: "删除所选项目",
      body:
        pane === "local"
          ? `将 ${entries.length} 项移到废纸篓：\n${entries.map((entry) => entry.name).join("\n")}`
          : `将从远端永久删除 ${entries.length} 项：\n${entries.map((entry) => entry.name).join("\n")}`,
      action: () => {
        void runPaneAction(async () => {
          for (const entry of entries) {
            if (pane === "local") {
              await api.localTrash(entry.path);
            } else {
              await api.sftpRemove(sessionId, entry.path, entry.isDir);
            }
          }
          if (pane === "local") await loadLocal(local.path);
          else await loadRemote(sessionId, remote.path);
        });
      },
    });
  };

  const renameSelection = (pane: "local" | "remote") => {
    const state = pane === "local" ? local : remote;
    const entries = selectedEntries(state);
    if (entries.length !== 1) return;
    setPrompt({ pane, kind: "rename", entry: entries[0] });
  };

  const navigate = (
    pane: "local" | "remote",
    path: string,
    pushHistory = true,
  ) => {
    if (pushHistory) {
      if (pane === "local") {
        setLocal((current) => ({
          ...current,
          back: [...current.back, current.path],
          forward: [],
        }));
      } else {
        setRemote((current) => ({
          ...current,
          back: [...current.back, current.path],
          forward: [],
        }));
      }
    }
    if (pane === "local") void loadLocal(path);
    else if (sessionId) void loadRemote(sessionId, path);
  };

  const goUp = (pane: "local" | "remote") => {
    const state = pane === "local" ? local : remote;
    if (!state.path || state.path === "/") return;
    navigate(pane, parentPath(state.path));
  };

  const goBack = (pane: "local" | "remote") => {
    if (pane === "local") {
      if (!local.back.length) return;
      const target = local.back[local.back.length - 1];
      setLocal((current) => ({
        ...current,
        back: current.back.slice(0, -1),
        forward: [current.path, ...current.forward],
      }));
      void loadLocal(target);
    } else {
      if (!remote.back.length || !sessionId) return;
      const target = remote.back[remote.back.length - 1];
      setRemote((current) => ({
        ...current,
        back: current.back.slice(0, -1),
        forward: [current.path, ...current.forward],
      }));
      void loadRemote(sessionId, target);
    }
  };

  const goForward = (pane: "local" | "remote") => {
    if (pane === "local") {
      if (!local.forward.length) return;
      const target = local.forward[0];
      setLocal((current) => ({
        ...current,
        forward: current.forward.slice(1),
        back: [...current.back, current.path],
      }));
      void loadLocal(target);
    } else {
      if (!remote.forward.length || !sessionId) return;
      const target = remote.forward[0];
      setRemote((current) => ({
        ...current,
        forward: current.forward.slice(1),
        back: [...current.back, current.path],
      }));
      void loadRemote(sessionId, target);
    }
  };

  if (fatal) {
    return (
      <div className="files-window">
        <div className="files-fatal">
          <strong>无法打开文件传输</strong>
          <p>{fatal}</p>
          <p className="hint">若尚未完成一次性设置，请在主窗口点击该设备的「终端」完成设置后再试。</p>
          <button type="button" className="button" onClick={() => void getCurrentWindow().close()}>
            关闭
          </button>
        </div>
      </div>
    );
  }

  const activeCount = tasks.filter(
    (task) => task.state === "running" || task.state === "pending",
  ).length;

  return (
    <div className="files-window">
      <div className="files-window-top">
        <Pane
          side="local"
          title="本机"
          subtitle={local.path}
          state={local}
          sort={sort}
          showHidden={showHidden}
          onSort={setSort}
          onShowHidden={setShowHidden}
          onNavigate={(path) => navigate("local", path)}
          onUp={() => goUp("local")}
          onBack={() => goBack("local")}
          onForward={() => goForward("local")}
          onRefresh={() => void loadLocal(local.path)}
          onMkdir={() => setPrompt({ pane: "local", kind: "mkdir" })}
          onRename={() => renameSelection("local")}
          onDelete={() => deleteSelection("local")}
          onSelection={(paths) =>
            setLocal((current) => ({ ...current, selected: new Set(paths) }))
          }
        />
        <div className="files-transfer-column">
          <button
            type="button"
            className="button primary"
            disabled={!local.selected.size}
            onClick={() => void uploadSelection()}
            title="发送到远端"
          >
            发送 →
          </button>
          <button
            type="button"
            className="button"
            disabled={!remote.selected.size}
            onClick={() => void downloadSelection()}
            title="下载到本机"
          >
            ← 下载
          </button>
          <button
            type="button"
            className="button ghost small"
            onClick={() => {
              setLocal((current) => ({
                ...current,
                selected: new Set(current.entries.map((entry) => entry.path)),
              }));
            }}
          >
            全选本机
          </button>
          <button
            type="button"
            className="button ghost small"
            onClick={() => {
              setRemote((current) => ({
                ...current,
                selected: new Set(current.entries.map((entry) => entry.path)),
              }));
            }}
          >
            全选远端
          </button>
        </div>
        <Pane
          side="remote"
          title={context?.deviceName ?? "远端"}
          subtitle={remote.path}
          state={remote}
          sort={sort}
          showHidden={showHidden}
          onSort={setSort}
          onShowHidden={setShowHidden}
          onNavigate={(path) => navigate("remote", path)}
          onUp={() => goUp("remote")}
          onBack={() => goBack("remote")}
          onForward={() => goForward("remote")}
          onRefresh={() => sessionId && void loadRemote(sessionId, remote.path)}
          onMkdir={() => setPrompt({ pane: "remote", kind: "mkdir" })}
          onRename={() => renameSelection("remote")}
          onDelete={() => deleteSelection("remote")}
          onSelection={(paths) =>
            setRemote((current) => ({ ...current, selected: new Set(paths) }))
          }
        />
      </div>

      <div className={`files-drop-hint ${dragOver ?? ""}`}>
        将文件或文件夹拖到本窗口即可发送到远端；也可以使用双栏按钮。
      </div>

      <div className="transfer-queue">
        <div className="transfer-queue-head">
          <strong>传输列表</strong>
          <span className="muted">{activeCount ? `${activeCount} 个进行中` : "空闲"}</span>
          <span className="transfer-queue-spacer" />
          <button
            type="button"
            className="button ghost small"
            onClick={() => {
              for (const task of tasksRef.current) {
                if (task.state === "running" && task.transferId) {
                  void api.sftpCancel(task.transferId).catch(() => undefined);
                }
              }
              setTaskList((current) =>
                current.filter((task) => task.state !== "completed" && task.state !== "cancelled"),
              );
            }}
          >
            清除完成/取消
          </button>
        </div>
        <div className="transfer-queue-body">
          {tasks.length === 0 && <div className="empty">暂无传输任务</div>}
          {tasks.map((task) => (
            <div className={`transfer-row ${task.state}`} key={task.key}>
              <span className="transfer-direction">{task.direction === "upload" ? "↑" : "↓"}</span>
              <span className="transfer-name" title={`${task.localPath} ↔ ${task.remotePath}`}>
                {task.name}
              </span>
              <span className="transfer-state">{stateText(task.state)}</span>
              <span className="transfer-bytes">
                {formatBytes(task.transferred)}
                {task.total ? ` / ${formatBytes(task.total)}` : ""}
              </span>
              <span className="transfer-speed">
                {task.state === "running" && task.speed ? `${formatBytes(task.speed)}/s` : ""}
              </span>
              <span className="transfer-progress">
                <span
                  style={{
                    width: `${
                      task.total && task.total > 0
                        ? Math.min(100, Math.round((task.transferred / task.total) * 100))
                        : task.state === "completed"
                          ? 100
                          : 4
                    }%`,
                  }}
                />
              </span>
              <span className="transfer-actions">
                {task.state === "running" && task.transferId && (
                  <button
                    type="button"
                    className="button ghost small"
                    onClick={() => {
                      void api.sftpCancel(task.transferId!).catch(() => undefined);
                      runningRef.current = false;
                      patchTask(task.key, { state: "paused" });
                    }}
                  >
                    暂停
                  </button>
                )}
                {task.state === "paused" && (
                  <button
                    type="button"
                    className="button ghost small"
                    onClick={() => {
                      patchTask(task.key, { state: "pending", transferred: 0, sha256: undefined });
                      window.setTimeout(() => void pump(), 0);
                    }}
                    title="下载会从 .part 继续；上传会从头开始"
                  >
                    继续
                  </button>
                )}
                {(task.state === "pending" || task.state === "running") && (
                  <button
                    type="button"
                    className="button ghost small"
                    onClick={() => {
                      if (task.transferId) void api.sftpCancel(task.transferId).catch(() => undefined);
                      patchTask(task.key, { state: "cancelled" });
                    }}
                  >
                    取消
                  </button>
                )}
                {task.state === "conflict" && (
                  <>
                    <button
                      type="button"
                      className="button ghost small"
                      onClick={() => {
                        patchTask(task.key, {
                          state: "pending",
                          overwrite: true,
                          message: undefined,
                        });
                        window.setTimeout(() => void pump(), 0);
                      }}
                    >
                      覆盖
                    </button>
                    <button
                      type="button"
                      className="button ghost small"
                      onClick={() => patchTask(task.key, { state: "cancelled" })}
                    >
                      跳过
                    </button>
                  </>
                )}
                {task.sha256 && (
                  <span className="mono transfer-sha" title={task.sha256}>
                    SHA256 {task.sha256.slice(0, 12)}…
                  </span>
                )}
                {task.message && <span className="transfer-error">{task.message}</span>}
              </span>
            </div>
          ))}
        </div>
      </div>

      {prompt && (
        <PromptDialog
          title={prompt.kind === "mkdir" ? "新建文件夹" : "重命名"}
          label={prompt.kind === "mkdir" ? "文件夹名称" : "新名称"}
          initial={prompt.kind === "rename" ? prompt.entry.name : ""}
          confirmLabel="确定"
          onCancel={() => setPrompt(null)}
          onConfirm={(value) => {
            const paneState = prompt.pane === "local" ? local : remote;
            const parent = paneState.path;
            const action =
              prompt.kind === "mkdir"
                ? prompt.pane === "local"
                  ? api.localMkdir(joinPath(parent, value))
                  : sessionId
                    ? api.sftpMkdir(sessionId, joinPath(parent, value))
                    : Promise.reject(new Error("SFTP 会话未就绪"))
                : prompt.pane === "local"
                  ? api.localRename(
                      prompt.entry.path,
                      joinPath(parentPath(prompt.entry.path), value),
                    )
                  : sessionId
                    ? api.sftpRename(
                        sessionId,
                        prompt.entry.path,
                        joinPath(parentPath(prompt.entry.path), value),
                      )
                    : Promise.reject(new Error("SFTP 会话未就绪"));
            void action
              .then(() => {
                setPrompt(null);
                if (prompt.pane === "local") void loadLocal(parent);
                else if (sessionId) void loadRemote(sessionId, parent);
              })
              .catch((failure) => {
                setPrompt(null);
                setConfirm({
                  title: "操作失败",
                  body: errorText(failure, copy),
                  action: () => undefined,
                });
              });
          }}
        />
      )}
      {confirm && (
        <Modal
          title={confirm.title}
          onClose={() => setConfirm(null)}
          footer={
            <>
              <button type="button" className="button ghost" onClick={() => setConfirm(null)}>
                取消
              </button>
              <button
                type="button"
                className="button danger"
                onClick={() => {
                  confirm.action();
                  setConfirm(null);
                }}
              >
                确定
              </button>
            </>
          }
        >
          <p style={{ whiteSpace: "pre-wrap" }}>{confirm.body}</p>
        </Modal>
      )}
    </div>
  );
}

function stateText(state: TransferState): string {
  switch (state) {
    case "pending":
      return "等待";
    case "running":
      return "传输中";
    case "paused":
      return "已暂停";
    case "conflict":
      return "冲突";
    case "completed":
      return "完成";
    case "failed":
      return "失败";
    case "cancelled":
      return "已取消";
  }
}

function Pane(props: {
  side: "local" | "remote";
  title: string;
  subtitle: string;
  state: PaneState;
  sort: { key: SortKey; ascending: boolean };
  showHidden: boolean;
  onSort: (sort: { key: SortKey; ascending: boolean }) => void;
  onShowHidden: (value: boolean) => void;
  onNavigate: (path: string) => void;
  onUp: () => void;
  onBack: () => void;
  onForward: () => void;
  onRefresh: () => void;
  onMkdir: () => void;
  onRename: () => void;
  onDelete: () => void;
  onSelection: (paths: string[]) => void;
}) {
  const { state } = props;
  const [pathDraft, setPathDraft] = useState(state.path);
  const anchor = useRef<string | null>(null);
  useEffect(() => setPathDraft(state.path), [state.path]);

  const entries = useMemo(() => {
    const visible = state.entries.filter(
      (entry) => props.showHidden || !entry.name.startsWith("."),
    );
    return sortEntries(visible, props.sort.key, props.sort.ascending);
  }, [state.entries, props.showHidden, props.sort]);

  const select = (entry: PaneEntry, event: ReactMouseEvent) => {
    const current = state.selected;
    let next: Set<string>;
    if (event.metaKey || event.ctrlKey) {
      next = new Set(current);
      if (next.has(entry.path)) next.delete(entry.path);
      else next.add(entry.path);
      anchor.current = entry.path;
    } else if (event.shiftKey && anchor.current) {
      const paths = entries.map((item) => item.path);
      const start = paths.indexOf(anchor.current);
      const end = paths.indexOf(entry.path);
      next = new Set(current);
      if (start >= 0 && end >= 0) {
        for (const path of paths.slice(Math.min(start, end), Math.max(start, end) + 1)) {
          next.add(path);
        }
      } else {
        next.add(entry.path);
      }
    } else {
      next = new Set([entry.path]);
      anchor.current = entry.path;
    }
    props.onSelection([...next]);
  };

  const toggleSort = (key: SortKey) => {
    props.onSort({
      key,
      ascending: props.sort.key === key ? !props.sort.ascending : true,
    });
  };

  return (
    <section className="file-pane">
      <header className="file-pane-head">
        <strong>{props.title}</strong>
        <span className="file-pane-path" title={state.path}>
          {state.path || "…"}
        </span>
      </header>
      <div className="file-pane-toolbar">
        <button type="button" className="button ghost small" onClick={props.onBack} disabled={!state.back.length} title="后退">
          ←
        </button>
        <button type="button" className="button ghost small" onClick={props.onForward} disabled={!state.forward.length} title="前进">
          →
        </button>
        <button type="button" className="button ghost small" onClick={props.onUp} disabled={!state.path || state.path === "/"} title="上一级">
          ↑
        </button>
        <button type="button" className="button ghost small" onClick={props.onRefresh} title="刷新">
          ↻
        </button>
        <button type="button" className="button ghost small" onClick={props.onMkdir} title="新建文件夹">
          + 文件夹
        </button>
        <button
          type="button"
          className="button ghost small"
          onClick={props.onRename}
          disabled={state.selected.size !== 1}
          title="重命名"
        >
          重命名
        </button>
        <button
          type="button"
          className="button ghost small"
          onClick={props.onDelete}
          disabled={!state.selected.size}
          title="删除"
        >
          删除
        </button>
        <label className="file-pane-hidden">
          <input
            type="checkbox"
            checked={props.showHidden}
            onChange={(event) => props.onShowHidden(event.target.checked)}
          />
          隐藏文件
        </label>
      </div>
      <form
        className="file-pane-pathbar"
        onSubmit={(event) => {
          event.preventDefault();
          if (pathDraft.trim()) props.onNavigate(pathDraft.trim());
        }}
      >
        <input
          value={pathDraft}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          onChange={(event) => setPathDraft(event.target.value)}
          aria-label="路径"
        />
      </form>
      <div className="file-pane-table">
        <div className="file-row file-row-head">
          <button type="button" onClick={() => toggleSort("name")}>
            名称
          </button>
          <button type="button" onClick={() => toggleSort("size")}>
            大小
          </button>
          <button type="button" onClick={() => toggleSort("modified")}>
            修改日期
          </button>
        </div>
        {state.loading ? (
          <div className="empty">正在读取…</div>
        ) : state.error ? (
          <div className="file-pane-error">{state.error}</div>
        ) : entries.length === 0 ? (
          <div className="empty">空文件夹</div>
        ) : (
          entries.map((entry) => (
            <div
              key={entry.path}
              className={`file-row ${state.selected.has(entry.path) ? "selected" : ""}`}
              onClick={(event) => select(entry, event)}
              onDoubleClick={() => {
                if (entry.isDir) props.onNavigate(entry.path);
              }}
            >
              <span className="file-name">
                <span className="file-kind" aria-hidden="true">
                  {entry.isDir ? "▸" : entry.isSymlink ? "↗" : " "}
                </span>
                {entry.name}
              </span>
              <span className="file-size">{entry.isDir ? "—" : formatBytes(entry.size)}</span>
              <span className="file-date">
                {entry.modified ? formatTime(entry.modified) : "—"}
              </span>
            </div>
          ))
        )}
      </div>
      <footer className="file-pane-foot">
        {state.selected.size} 项已选 · {entries.length} 项
      </footer>
    </section>
  );
}
