import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { UnsavedGuard } from "@/components/ui";
import { renderPage } from "@/components/test-utils";
import * as api from "@/lib/api";
import { QuitDialog } from "./QuitDialog";

vi.mock("@/lib/api");
const { quit } = vi.hoisted(() => ({ quit: { request: () => {} } }));
vi.mock("@/lib/bindings", () => ({
  events: {
    quitRequested: {
      listen: (callback: () => void) => {
        quit.request = callback;
        return Promise.resolve(() => {});
      },
    },
  },
}));

const page = (isDirty: boolean) => (
  <>
    <UnsavedGuard dirty={isDirty} />
    <QuitDialog />
  </>
);

describe("QuitDialog", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(api.setUnsavedChanges).mockResolvedValue(undefined);
    vi.mocked(api.confirmQuit).mockResolvedValue(undefined);
    vi.mocked(api.cancelQuit).mockResolvedValue(undefined);
  });

  it("有没有未保存的修改会告诉后端，离开表单后撤回", async () => {
    const { unmount } = renderPage(page(true));
    await waitFor(() =>
      expect(api.setUnsavedChanges).toHaveBeenLastCalledWith(true)
    );
    unmount();
    renderPage(page(false));
    expect(api.setUnsavedChanges).toHaveBeenLastCalledWith(false);
  });

  it("退出前先问：留下就取消，放弃才退出", () => {
    renderPage(page(true));
    act(() => quit.request());
    fireEvent.click(screen.getByRole("button", { name: "留下继续编辑" }));
    expect(api.cancelQuit).toHaveBeenCalled();
    expect(api.confirmQuit).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();

    act(() => quit.request());
    fireEvent.click(screen.getByRole("button", { name: "放弃修改并退出" }));
    expect(api.confirmQuit).toHaveBeenCalled();
  });
});
