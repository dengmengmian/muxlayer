import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderWithProviders } from "@/components/test-utils";
import { Button } from "./controls";
import { Dialog } from "./overlays";

function renderDialog({
  locked = false,
  onClose = vi.fn(),
}: {
  locked?: boolean;
  onClose?: () => void;
} = {}) {
  const result = renderWithProviders(
    <>
      <button type="button">outside</button>
      <Dialog
        open
        title="Test dialog"
        onClose={onClose}
        locked={locked}
        footer={
          <>
            <Button kind="default" data-autofocus onClick={onClose}>
              Safe close
            </Button>
            <Button kind="danger-solid">Danger confirm</Button>
          </>
        }
      >
        <input aria-label="Field" />
      </Dialog>
    </>
  );
  return { ...result, onClose };
}

describe("Dialog focus and keyboard accessibility (F09)", () => {
  it("puts initial focus on the data-autofocus safe button, not the danger action", async () => {
    renderDialog();
    const safe = screen.getByRole("button", { name: "Safe close" });
    await waitFor(() => expect(safe).toHaveFocus());
    expect(
      screen.getByRole("button", { name: "Danger confirm" })
    ).not.toHaveFocus();
  });

  it("marks background inert and loops Tab even when focus is outside the dialog", async () => {
    const { container } = renderDialog();
    expect(container.hasAttribute("inert")).toBe(true);
    const safe = screen.getByRole("button", { name: "Safe close" });
    await waitFor(() => expect(safe).toHaveFocus());
    const dialog = screen.getByRole("dialog");
    const buttons = dialog.querySelectorAll<HTMLButtonElement>("button");
    const first = buttons[0];
    const last = buttons[buttons.length - 1];

    last.focus();
    expect(last).toHaveFocus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(first).toHaveFocus();

    first.focus();
    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(last).toHaveFocus();

    const outside = screen.getByRole("button", { name: "outside" });
    outside.focus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(dialog.contains(document.activeElement)).toBe(true);
    expect(first).toHaveFocus();
  });

  it("ignores Escape while locked and restores focus after closing", async () => {
    const locked = renderDialog({ locked: true });
    fireEvent.keyDown(document, { key: "Escape" });
    expect(locked.onClose).not.toHaveBeenCalled();
    locked.unmount();

    const unlocked = renderDialog({ locked: false });
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Safe close" })).toHaveFocus()
    );
    fireEvent.keyDown(document, { key: "Escape" });
    expect(unlocked.onClose).toHaveBeenCalledTimes(1);
  });
});
