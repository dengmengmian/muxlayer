import claude from "@/assets/tool-claude-code.svg";
import codex from "@/assets/tool-codex-openai.svg";
import opencode from "@/assets/tool-opencode.svg";
import { tileInitial } from "@/lib/tiles";

export function BrandMark() {
  return (
    <span aria-hidden className="brand-mark">
      <svg width="18" height="18" viewBox="0 0 32 32">
        <path
          fill="currentColor"
          d="M2 23 9 5h6L8 23zm9 4 9-22h6l-9 22zM21 27l6-14 4 10-2 4z"
        />
      </svg>
    </span>
  );
}

export function ToolLogo({
  id,
  name,
  size = 24,
}: {
  id?: string;
  name: string;
  size?: 16 | 20 | 24;
}) {
  const key = (id ?? name).toLowerCase().replace(/[ _-]/g, "");
  const src = /^claude(code)?$/.test(key)
    ? claude
    : /^codex(cli|clirs|native)?$/.test(key)
      ? codex
      : key === "opencode"
        ? opencode
        : null;
  return (
    <span
      className="tool-logo"
      data-size={size}
      style={{ width: size, height: size }}
      aria-hidden
    >
      {src ? (
        <img data-brand={src === claude ? "claude" : key} src={src} alt="" />
      ) : (
        tileInitial(name)
      )}
    </span>
  );
}
