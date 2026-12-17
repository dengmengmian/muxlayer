import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ToolLogo } from "./ToolLogo";

const TOOLS: readonly (readonly [string, string])[] = [
  ["claude_code", "Claude Code"],
  ["claude_desktop", "Claude Desktop"],
  ["codex", "Codex"],
  ["opencode", "OpenCode"],
  ["atomcode", "AtomCode"],
  ["gemini", "Gemini CLI"],
  ["kimi_cli", "Kimi CLI"],
  ["grok_build", "Grok Build"],
  ["deepseek_harness", "DeepSeek Harness"],
  ["codeleveler", "CodeLeveler"],
];

describe("ToolLogo", () => {
  it.each(TOOLS)("renders the official mark for %s", (id, name) => {
    const { container } = render(<ToolLogo id={id} name={name} />);
    expect(container.querySelector("img")).not.toBeNull();
  });

  it("matches by display name alone", () => {
    const { container } = render(<ToolLogo name="Claude Desktop" />);
    expect(container.querySelector("img")).not.toBeNull();
  });

  it("keeps the initial for unknown tools", () => {
    const { container } = render(<ToolLogo name="Future CLI" />);
    expect(container.querySelector("img")).toBeNull();
    expect(container).toHaveTextContent("F");
  });
});
