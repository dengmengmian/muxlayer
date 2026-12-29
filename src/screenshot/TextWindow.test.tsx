import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({
  label: "shot-translate-1",
  screenshotRecognize: vi.fn(),
  screenshotTranslate: vi.fn(),
}));
vi.mock("@/lib/bindings", () => ({ commands: ipc }));
vi.mock("@/app/App", () => ({ App: () => null }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ label: ipc.label }),
}));

beforeEach(() => {
  vi.resetModules();
  vi.clearAllMocks();
  localStorage.setItem("agentgate_locale", "zh");
  document.body.innerHTML = '<div id="root"></div>';
  ipc.label = "shot-translate-1";
});

it("keeps OCR retry available when the target changes after an error", async () => {
  ipc.screenshotRecognize.mockResolvedValue({
    status: "error",
    error: { code: "GATEWAY_NOT_RUNNING" },
  });
  await act(async () => {
    await import("../main");
  });
  expect(await screen.findByRole("alert")).toHaveTextContent("网关");
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "ja" } });
  fireEvent.click(screen.getByRole("button", { name: "重试" }));
  await waitFor(() => expect(ipc.screenshotRecognize).toHaveBeenCalledTimes(2));
});

it("translates the crop by source language and allows a different target", async () => {
  ipc.screenshotRecognize.mockResolvedValue({
    status: "ok",
    data: {
      png: "",
      remote: false,
      lines: [{ text: "Save file", rect: [0, 0, 1, 1] }],
    },
  });
  ipc.screenshotTranslate.mockResolvedValue({
    status: "ok",
    data: ["保存文件"],
  });
  await act(async () => {
    await import("../main");
  });
  await waitFor(() =>
    expect(ipc.screenshotTranslate).toHaveBeenCalledWith(["Save file"], "zh")
  );
  expect(ipc.screenshotRecognize).toHaveBeenCalledTimes(1);
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "ja" } });
  await waitFor(() =>
    expect(ipc.screenshotTranslate).toHaveBeenLastCalledWith(
      ["Save file"],
      "ja"
    )
  );
});

it("waits for the translation button in OCR mode and translates Chinese to English", async () => {
  ipc.label = "shot-ocr-2";
  ipc.screenshotTranslate.mockResolvedValue({
    status: "ok",
    data: ["Save file"],
  });
  ipc.screenshotRecognize.mockResolvedValue({
    status: "ok",
    data: {
      png: "",
      remote: false,
      lines: [{ text: "保存文件", rect: [0, 0, 1, 1] }],
    },
  });
  await act(async () => {
    await import("../main");
  });
  expect(await screen.findByDisplayValue("保存文件")).toBeVisible();
  expect(ipc.screenshotTranslate).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "翻译" }));
  await waitFor(() =>
    expect(ipc.screenshotTranslate).toHaveBeenCalledWith(["保存文件"], "en")
  );
});
