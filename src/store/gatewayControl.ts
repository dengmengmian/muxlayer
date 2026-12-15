// 网关启停的唯一入口。侧栏、命令面板、设置页都走这里，
// 运行状态只存在 useGatewayStatus 里，这里只记「正在做什么」和「上次为什么没启动」。
import { create } from "zustand";
import * as api from "@/lib/api";
import { useGatewayStatus } from "./global";
import { activeRequestCount, useLines } from "./lines";

type Pending = "starting" | "stopping" | "restarting" | null;

export interface GatewayStartError {
  code: string;
  message: string;
}

interface GatewayControl {
  pending: Pending;
  startError: GatewayStartError | null;
  start: () => Promise<void>;
  stop: () => Promise<void>;
  restart: () => Promise<void>;
  /// 等用户确认的操作。侧栏、命令面板、设置页共用同一个确认弹窗。
  confirming: "stop" | "restart" | null;
  askStop: () => void;
  /// 没有请求在处理时重启不影响任何人，直接执行。
  askRestart: () => Promise<void>;
  dismiss: () => void;
  /// 应用启动时的自动启动可能已经失败，把原因取回来显示。
  loadStartError: () => Promise<void>;
}

export const useGatewayControl = create<GatewayControl>()((set, get) => {
  const run = async (
    pending: Exclude<Pending, null>,
    command: () => Promise<api.GatewayStatus>
  ) => {
    if (get().pending) return;
    set({ pending, startError: null });
    try {
      useGatewayStatus.getState().setValue(await command());
    } catch (reason) {
      const error = reason as api.AppError;
      if (pending !== "stopping") {
        set({ startError: { code: error.code, message: error.message } });
      }
      await useGatewayStatus.getState().refetch();
      throw reason;
    } finally {
      set({ pending: null });
    }
  };
  return {
    pending: null,
    startError: null,
    start: () => run("starting", api.startGateway),
    stop: () => run("stopping", api.stopGateway),
    restart: () => run("restarting", api.restartGateway),
    confirming: null,
    askStop: () => set({ confirming: "stop" }),
    askRestart: async () => {
      if (activeRequestCount(useLines.getState().value) === 0) {
        return get().restart();
      }
      set({ confirming: "restart" });
    },
    dismiss: () => set({ confirming: null }),
    loadStartError: async () => {
      const status = await api.getGatewayManagerStatus();
      if (status.model?.running || !status.model_start_error) return;
      if (get().pending || get().startError) return;
      set({ startError: { code: "", message: status.model_start_error } });
    },
  };
});
