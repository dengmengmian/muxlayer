import { useRef, useState } from "react";
import { useProviders } from "@/store/global";
import { useClients } from "@/store/clients";
import { useLines } from "@/store/lines";
import {
  SETUP_STEPS,
  SetupFailure,
  ensureGateway,
  fillEmptyLines,
  readModels,
  saveProvider,
  verifyClients,
  writeClients,
  type ProviderDraft,
  type SetupStep,
  type SetupTarget,
} from "./runSetup";

export type StepState = "waiting" | "running" | "ok" | "failed" | "skipped";
export interface SetupRun {
  steps: Record<SetupStep, StepState>;
  failure: {
    step: SetupStep;
    detail: string;
    messageKey?: string;
    status?: number;
  } | null;
  isDone: boolean;
}

const FRESH: SetupRun = {
  steps: {
    provider: "waiting",
    models: "waiting",
    gateway: "waiting",
    clients: "waiting",
    verify: "waiting",
  },
  failure: null,
  isDone: false,
};

/// 逐步执行，哪步失败停在哪步：密钥不对时不会去改工具的配置文件。
export function useSetupRun() {
  const [run, setRun] = useState<SetupRun>(FRESH);
  const providerId = useRef<string | null>(null);
  const isRunning = useRef(false);

  const mark = (step: SetupStep, state: StepState) =>
    setRun((r) => ({ ...r, steps: { ...r.steps, [step]: state } }));

  const start = async (
    draft: ProviderDraft,
    targets: SetupTarget[],
    from: SetupStep = "provider"
  ) => {
    if (isRunning.current) return;
    isRunning.current = true;
    const work: Record<SetupStep, () => Promise<void>> = {
      provider: async () => {
        providerId.current = await saveProvider(draft, providerId.current);
        await fillEmptyLines(providerId.current);
      },
      models: () => readModels(providerId.current ?? "", draft.type),
      gateway: ensureGateway,
      clients: () => writeClients(targets),
      verify: () => verifyClients(targets),
    };
    const first = SETUP_STEPS.indexOf(from);
    setRun((r) => ({
      isDone: false,
      failure: null,
      steps: Object.fromEntries(
        SETUP_STEPS.map((step, i) => [
          step,
          i >= first
            ? "waiting"
            : r.steps[step] === "failed"
              ? "skipped"
              : r.steps[step],
        ])
      ) as SetupRun["steps"],
    }));
    let current: SetupStep = from;
    try {
      for (current of SETUP_STEPS.slice(first)) {
        mark(current, "running");
        await work[current]();
        mark(current, "ok");
      }
      setRun((r) => ({ ...r, isDone: true }));
    } catch (reason) {
      const error = reason as Error;
      const known = reason instanceof SetupFailure ? reason : null;
      mark(current, "failed");
      setRun((r) => ({
        ...r,
        failure: {
          step: current,
          detail: error.message ?? String(reason),
          messageKey: known?.messageKey,
          status: known?.status,
        },
      }));
    } finally {
      isRunning.current = false;
      await Promise.allSettled([
        useProviders.getState().refetch(),
        useClients.getState().refresh(),
        useLines.getState().refresh(),
      ]);
    }
  };
  return { run, start };
}
