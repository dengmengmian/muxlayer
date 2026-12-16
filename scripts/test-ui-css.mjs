// 颜色对比度和基础无障碍约束。布局是否溢出由 test-playwright-smoke 在真实浏览器里查。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const css = readFileSync(new URL("../src/index.css", import.meta.url), "utf8");
const MIN_TEXT_CONTRAST = 4.5;

function luminance(hex) {
  const [r, g, b] = hex
    .slice(1)
    .match(/.{2}/g)
    .map((channel) => Number.parseInt(channel, 16) / 255)
    .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a, b) {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light + 0.05) / (dark + 0.05);
}

function block(selector) {
  const start = css.indexOf(`${selector} {`);
  assert.ok(start >= 0, `missing CSS block ${selector}`);
  return css.slice(start, css.indexOf("\n}", start));
}

function palette(selector) {
  return Object.fromEntries(
    [...block(selector).matchAll(/--color-([\w-]+):\s*(#[0-9a-fA-F]{6})/g)].map(
      ([, name, value]) => [name, value]
    )
  );
}

const SURFACES = [
  "bg",
  "sidebar",
  "card",
  "card-secondary",
  "hover",
  "selected",
];
const STATUS = ["success", "warning", "error", "info"];
const PAIRS = [
  ...["text-primary", "text-secondary"].flatMap((text) =>
    SURFACES.map((surface) => [text, surface])
  ),
  ...["bg", "sidebar", "card", "hover"].map((s) => ["text-muted", s]),
  ...STATUS.flatMap((s) => ["bg", "card", `${s}-soft`].map((b) => [s, b])),
  ["on-accent", "accent"],
  ["on-accent", "error"],
  ["on-accent", "info"],
];

const light = palette("@theme");
const dark = palette('[data-theme="dark"]');
for (const [name, colors] of Object.entries({ light, dark })) {
  for (const [text, surface] of PAIRS) {
    assert.ok(colors[text], `${name} theme is missing ${text}`);
    assert.ok(colors[surface], `${name} theme is missing ${surface}`);
    const ratio = contrast(colors[text], colors[surface]);
    assert.ok(
      ratio >= MIN_TEXT_CONTRAST,
      `${name}: ${text} on ${surface} is ${ratio.toFixed(2)}:1`
    );
  }
}
assert.deepEqual(
  Object.keys(dark).sort(),
  Object.keys(light).sort(),
  "both themes must define the same colors"
);

assert.match(css, /:focus-visible\s*\{[^}]*outline:\s*2px solid/);
assert.match(css, /@media\s*\(prefers-reduced-motion:\s*reduce\)/);
assert.match(css, /animation-duration:\s*0\.01ms\s*!important/);
assert.match(css, /scroll-behavior:\s*auto\s*!important/);
const fontSizes = [...css.matchAll(/font-size:\s*([\d.]+)px/g)].map(
  (m) => +m[1]
);
assert.ok(
  fontSizes.every((size) => size >= 12),
  `font sizes below 12px: ${fontSizes.filter((size) => size < 12)}`
);

console.log(`UI color checks passed (${PAIRS.length * 2} pairs).`);

assert.equal(light.sidebar, "#f3f3f2");
assert.equal(dark.sidebar, "#050506");
assert.equal(light.accent, light["text-primary"]);
assert.equal(dark.accent, dark["text-primary"]);
assert.match(css, /@font-face\s*\{[^}]*Geist/);

// Tailwind 内联阴影值。颜色常量会导致深色模式仍显示亮色描边。
for (const shadow of ["hairline", "control", "pop", "panel"]) {
  const value = css.match(new RegExp(`--shadow-${shadow}:([^;]+)`))?.[1];
  assert.ok(
    value?.includes("var("),
    `shadow-${shadow} must follow theme changes`
  );
}
