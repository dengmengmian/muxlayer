import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { I18nProvider, useI18n } from "./i18n";
import { en } from "./i18n/en";
import { zh } from "./i18n/zh";

function TestComponent() {
  const { locale, setLocale, t } = useI18n();
  return (
    <div>
      <span data-testid="locale">{locale}</span>
      <span data-testid="dashboard">{t("shell.providers", "fallback")}</span>
      <span data-testid="missing">{t("missing.key", "fallback")}</span>
      <button onClick={() => setLocale("zh")}>switch</button>
    </div>
  );
}

describe("I18nProvider", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  afterEach(() => {
    localStorage.clear();
  });

  it("defaults to navigator language when no saved preference", () => {
    render(
      <I18nProvider>
        <TestComponent />
      </I18nProvider>
    );
    const expectedLocale = navigator.language.startsWith("zh") ? "zh" : "en";
    expect(screen.getByTestId("locale").textContent).toBe(expectedLocale);
  });

  it("uses saved locale from localStorage", () => {
    localStorage.setItem("agentgate_locale", "zh");
    render(
      <I18nProvider>
        <TestComponent />
      </I18nProvider>
    );
    expect(screen.getByTestId("locale").textContent).toBe("zh");
    expect(screen.getByTestId("dashboard").textContent).toBe("供应商");
  });

  it("translates known keys and falls back for unknown keys", () => {
    render(
      <I18nProvider>
        <TestComponent />
      </I18nProvider>
    );
    expect(screen.getByTestId("dashboard").textContent).toBe("Providers");
    expect(screen.getByTestId("missing").textContent).toBe("fallback");
  });

  it("switches locale and persists to localStorage", async () => {
    render(
      <I18nProvider>
        <TestComponent />
      </I18nProvider>
    );
    fireEvent.click(screen.getByText("switch"));
    await waitFor(() => {
      expect(screen.getByTestId("locale").textContent).toBe("zh");
    });
    expect(screen.getByTestId("dashboard").textContent).toBe("供应商");
    expect(localStorage.getItem("agentgate_locale")).toBe("zh");
  });

  it("returns the key itself when no translation and no fallback", () => {
    function NoFallback() {
      const { t } = useI18n();
      return <span>{t("no.such.key")}</span>;
    }
    render(
      <I18nProvider>
        <NoFallback />
      </I18nProvider>
    );
    expect(screen.getByText("no.such.key")).toBeInTheDocument();
  });
});

describe("translation tables", () => {
  it("en and zh define exactly the same keys", () => {
    expect(Object.keys(zh).sort()).toEqual(Object.keys(en).sort());
  });

  it("has no empty strings in either locale", () => {
    const empty = [
      ...Object.entries(en).map(([k, v]) => [`en:${k}`, v] as const),
      ...Object.entries(zh).map(([k, v]) => [`zh:${k}`, v] as const),
    ]
      .filter(([, v]) => v.trim() === "")
      .map(([k]) => k);
    expect(empty).toEqual([]);
  });
});

describe("文案与代码对得上", () => {
  const sources = Object.entries(
    import.meta.glob<string>("/src/**/*.{ts,tsx}", {
      eager: true,
      query: "?raw",
      import: "default",
    })
  )
    .filter(([path]) => !path.includes(".test.") && !path.includes("/i18n/"))
    .map(([, text]) => text)
    .join("\n");
  const tables = import.meta.glob<Record<string, object>>(
    "/src/lib/i18n/messages/*.ts",
    { eager: true }
  );
  const defined = new Set([
    ...Object.keys(zh),
    ...Object.values(tables).flatMap((module) =>
      Object.values(module).flatMap((table) => Object.keys(table))
    ),
  ]);

  it("代码里写明的键都有译文", () => {
    const used = [...sources.matchAll(/\bt\(\s*"([^"]+)"/g)].map((m) => m[1]);
    expect(used.length).toBeGreaterThan(500);
    expect([...new Set(used)].filter((key) => !defined.has(key))).toEqual([]);
  });

  it("没有留下没人用的译文", () => {
    const prefixes = [
      ...sources.matchAll(/`([a-zA-Z_][\w.-]*\.[\w.-]*)\$\{/g),
    ].map((m) => m[1]);
    const unused = [...defined].filter(
      (key) =>
        !sources.includes(`"${key}"`) &&
        !prefixes.some((prefix) => key.startsWith(prefix))
    );
    expect(unused).toEqual([]);
  });
});
