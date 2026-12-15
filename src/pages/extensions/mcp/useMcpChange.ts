import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/lib/api";
import { restoreClientHistory } from "@/lib/clientRestore";
import type {
  AppError,
  ClientId,
  McpChangeRequest,
  McpTargetOutcome,
  McpTargetPreview,
} from "@/lib/bindings";

/// 一次改动落到一个工具上的预览和结果。
export interface ChangeStep {
  requestIndex: number;
  preview: McpTargetPreview;
  outcome: McpTargetOutcome | null;
}

const CONFIG_CHANGED = "MCP_CONFIG_CHANGED";

async function planAll(requests: McpChangeRequest[]): Promise<ChangeStep[]> {
  const steps: ChangeStep[] = [];
  for (const [requestIndex, request] of requests.entries()) {
    const previews = await api.previewMcpChange(request);
    steps.push(
      ...previews.map((preview) => ({ requestIndex, preview, outcome: null }))
    );
  }
  return steps;
}

const contentOf = (preview: McpTargetPreview) =>
  JSON.stringify([preview.client, preview.changes]);

/// 同一个文件里要改两处时，前一处写完指纹就变了：重新取，但内容必须还是用户看过的那些。
async function freshPreviews(
  request: McpChangeRequest,
  reviewed: McpTargetPreview[],
  written: Set<ClientId>
): Promise<McpTargetPreview[] | null> {
  if (!reviewed.some((preview) => written.has(preview.client))) return reviewed;
  const latest = await api.previewMcpChange(request);
  const isSame = reviewed.every((preview, index) => {
    const now = latest[index];
    return now !== undefined && contentOf(now) === contentOf(preview);
  });
  return isSame ? latest : null;
}

function failed(error: AppError): McpTargetOutcome {
  return { state: "failed", error };
}

export function useMcpChange(
  initial: McpChangeRequest[],
  onChanged: () => Promise<void>
) {
  const [requests, setRequests] = useState(initial);
  const [steps, setSteps] = useState<ChangeStep[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isStale, setStale] = useState(false);
  const [busy, setBusy] = useState(false);
  const [undoIds, setUndoIds] = useState<string[]>([]);
  const latestLoad = useRef(0);

  const load = useCallback(async (next: McpChangeRequest[]) => {
    const mine = ++latestLoad.current;
    setSteps(null);
    setError(null);
    try {
      const planned = await planAll(next);
      if (mine === latestLoad.current) setSteps(planned);
    } catch (reason) {
      if (mine === latestLoad.current) setError((reason as AppError).message);
    }
  }, []);
  useEffect(() => {
    void load(requests);
  }, [load, requests]);

  const runOne = async (
    index: number,
    reviewed: McpTargetPreview[],
    written: Set<ClientId>
  ): Promise<McpTargetOutcome[]> => {
    const request = requests[index];
    const previews = await freshPreviews(request, reviewed, written);
    if (!previews) {
      const changed = { code: CONFIG_CHANGED } as AppError;
      return reviewed.map(() => failed(changed));
    }
    const results = await api.executeMcpChange(
      request,
      previews.flatMap(({ client, fingerprint }) =>
        fingerprint ? [{ client, fingerprint }] : []
      )
    );
    return reviewed.map((preview) => {
      const result = results.find((item) => item.client === preview.client);
      return result?.outcome ?? failed({ code: CONFIG_CHANGED } as AppError);
    });
  };

  const run = async () => {
    if (!steps || busy) return;
    setBusy(true);
    setStale(false);
    const done: ChangeStep[] = [];
    const written = new Set<ClientId>();
    for (const index of requests.keys()) {
      const own = steps.filter((step) => step.requestIndex === index);
      const reviewed = own.map((step) => step.preview);
      const outcomes = await runOne(index, reviewed, written).catch(
        (reason: AppError) => own.map(() => failed(reason))
      );
      own.forEach((step, position) => {
        const outcome = outcomes[position];
        done.push({ ...step, outcome });
        if (outcome.state === "written") written.add(step.preview.client);
      });
    }
    const fresh = done.flatMap(({ outcome }) =>
      outcome?.state === "written" ? [outcome.undo_history_id] : []
    );
    setUndoIds((ids) => [...ids, ...fresh]);
    const isNothingWritten = fresh.length === 0;
    const isAllStale = done.every(
      ({ outcome }) =>
        outcome?.state === "failed" && outcome.error.code === CONFIG_CHANGED
    );
    if (isNothingWritten && isAllStale) {
      // 一个都没写，直接换成最新的对比让用户重新确认。
      await load(requests);
      setStale(true);
    } else {
      setSteps(done);
      await onChanged();
    }
    setBusy(false);
  };

  const retryFailed = () => {
    const indexes = new Set(
      steps
        ?.filter((step) => step.outcome?.state === "failed")
        .map((step) => step.requestIndex)
    );
    setRequests(requests.filter((_, index) => indexes.has(index)));
  };

  /// 返回没能恢复的数量和最后一个原因。
  const undo = async () => {
    setBusy(true);
    const left: string[] = [];
    let reason = "";
    // 同一个文件改过两次时，要从最后一次往前退。
    for (const id of [...undoIds].reverse()) {
      try {
        await restoreClientHistory(id);
      } catch (cause) {
        left.push(id);
        reason = (cause as AppError).message;
      }
    }
    setUndoIds(left.reverse());
    await onChanged();
    setBusy(false);
    return { failed: left.length, reason };
  };

  return { steps, error, isStale, busy, undoIds, run, retryFailed, undo };
}
