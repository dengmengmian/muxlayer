import atomcode from "@/assets/tool-atomcode.svg";
import claude from "@/assets/tool-claude-code.svg";
import codeleveler from "@/assets/tool-codeleveler.svg";
import codex from "@/assets/tool-codex-openai.svg";
import deepseek from "@/assets/tool-deepseek.svg";
import gemini from "@/assets/tool-gemini.svg";
import grok from "@/assets/tool-grok-build.png";
import kimi from "@/assets/tool-kimi.svg";
import opencode from "@/assets/tool-opencode.svg";
import { tileInitial } from "@/lib/tiles";

export function BrandMark() {
  return (
    <span aria-hidden className="brand-mark">
      <svg width="28" height="28" viewBox="0 0 32 32">
        <path
          fill="currentColor"
          d="M2 23 9 5h6L8 23zm9 4 9-22h6l-9 22zM21 27l6-14 4 10-2 4z"
        />
      </svg>
    </span>
  );
}

interface BrandLogo {
  src: string;
  brand: string;
  /// 单色标，深色主题下反相。
  mono?: boolean;
}

const BRANDS: readonly (readonly [RegExp, BrandLogo])[] = [
  [/^claude(code|desktop)?$/, { src: claude, brand: "claude" }],
  [/^codex(cli|rs|native)?$/, { src: codex, brand: "codex", mono: true }],
  [/^opencode$/, { src: opencode, brand: "opencode", mono: true }],
  [/^atomcode$/, { src: atomcode, brand: "atomcode" }],
  [/^(gemini|geminicli)$/, { src: gemini, brand: "gemini" }],
  [/^(kimi|kimicli)$/, { src: kimi, brand: "kimi", mono: true }],
  [/^(grok|grokbuild)$/, { src: grok, brand: "grok", mono: true }],
  [/^(deepseek|deepseekharness|dsh)$/, { src: deepseek, brand: "deepseek" }],
  [
    /^(codeleveler|leveler)$/,
    { src: codeleveler, brand: "codeleveler", mono: true },
  ],
];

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
  const logo = BRANDS.find(([pattern]) => pattern.test(key))?.[1];
  return (
    <span
      className="tool-logo"
      data-size={size}
      style={{ width: size, height: size }}
      aria-hidden
    >
      {logo ? (
        <img
          data-brand={logo.brand}
          data-mono={logo.mono ? "true" : undefined}
          src={logo.src}
          alt=""
        />
      ) : (
        tileInitial(name)
      )}
    </span>
  );
}
