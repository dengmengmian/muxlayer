// Agent 互调的状态。测试会跑一两分钟，用户可能离开页面，所以进度和结果放在页面外面。
import { create } from "zustand";
import * as api from "@/lib/api";
import type {
  AgentGatewayOverview,
  AgentGatewayTestResult,
  GatewayManagerStatus,
} from "@/lib/bindings";

export type AgentTest =
  | { status: "running" }
  | { status: "done"; result: AgentGatewayTestResult }
  | { status: "failed"; error: api.AppError };

interface AgentGatewayStore {
  overview: AgentGatewayOverview | null;
  overviewError: string | null;
  isDetecting: boolean;
  manager: GatewayManagerStatus | null;
  managerError: string | null;
  tests: Record<string, AgentTest>;
  /// 检测本机装了什么、配置写没写。要起子进程，只在进页面和操作之后做。
  detect: () => Promise<void>;
  /// 服务现在的状态，可以轮询。
  refreshManager: () => Promise<void>;
  test: (agentId: string) => Promise<void>;
}

export const useAgentGateway = create<AgentGatewayStore>()((set, get) => {
  let latestDetect = 0;
  let latestManager = 0;
  const setTest = (agentId: string, test: AgentTest) =>
    set((state) => ({ tests: { ...state.tests, [agentId]: test } }));
  return {
    overview: null,
    overviewError: null,
    isDetecting: false,
    manager: null,
    managerError: null,
    tests: {},
    detect: async () => {
      const mine = ++latestDetect;
      set({ isDetecting: true });
      try {
        const overview = await api.getAgentGatewayOverview();
        if (mine === latestDetect) set({ overview, overviewError: null });
      } catch (reason) {
        if (mine === latestDetect) {
          set({ overviewError: (reason as api.AppError).message });
        }
      } finally {
        if (mine === latestDetect) set({ isDetecting: false });
      }
    },
    refreshManager: async () => {
      const mine = ++latestManager;
      try {
        const manager = await api.getGatewayManagerStatus();
        if (mine === latestManager) set({ manager, managerError: null });
      } catch (reason) {
        if (mine === latestManager) {
          set({ managerError: (reason as api.AppError).message });
        }
      }
    },
    test: async (agentId) => {
      if (get().tests[agentId]?.status === "running") return;
      setTest(agentId, { status: "running" });
      try {
        const result = await api.testAgentGatewayAgent(agentId, true);
        setTest(agentId, { status: "done", result });
      } catch (reason) {
        setTest(agentId, { status: "failed", error: reason as api.AppError });
      }
      await Promise.all([get().detect(), get().refreshManager()]);
    },
  };
});
