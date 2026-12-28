import { expect, it, vi } from "vitest";
import { networkApi } from "./networkApi";
const { listen, stop, diagnose } = vi.hoisted(() => ({
  listen: vi.fn(),
  stop: vi.fn(),
  diagnose: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("./bindings", () => ({ commands: { networkDiagnose: diagnose } }));

it("scopes diagnostic progress to the requesting window and run, and removes listeners on failure", async () => {
  const controller = new AbortController();
  const progress = vi.fn();
  listen.mockResolvedValue(stop);
  diagnose.mockImplementation(async () => {
    const send = listen.mock.calls[0][1];
    send({ payload: { id: "other", check: { key: "internet" } } });
    send({ payload: { id: "test", check: { key: "dns" } } });
    controller.abort();
    send({ payload: { id: "test", check: { key: "node" } } });
    return {
      status: "error",
      error: { code: "diagnosis_changed", message: "changed" },
    };
  });
  await expect(
    networkApi.diagnose("test", progress, controller.signal)
  ).rejects.toMatchObject({ code: "diagnosis_changed" });
  expect(progress.mock.calls).toEqual([[{ key: "dns" }]]);
  expect(stop).toHaveBeenCalledOnce();
  expect(listen.mock.calls[0][2]).toEqual({
    target: { kind: "WebviewWindow", label: "main" },
  });
});
