import { describe, expect, it } from "vitest";
import { formatInvokeError } from "./errors";

describe("formatInvokeError", () => {
  it("formats AppError-shaped objects", () => {
    expect(
      formatInvokeError({
        code: "clipboard_off",
        message: "history not available",
      })
    ).toBe("history not available");
  });

  it("preserves the original error message and detail", () => {
    expect(
      formatInvokeError({ message: "read failed", detail: "decrypt failed" })
    ).toBe("read failed — decrypt failed");
  });

  it("never returns object Object", () => {
    expect(formatInvokeError({ code: "x", message: "y" })).not.toContain(
      "object Object"
    );
  });
});
