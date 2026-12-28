import {
  createContext,
  useContext,
  useState,
  useCallback,
  useEffect,
  type ReactNode,
} from "react";
import { en } from "./i18n/en";
import { zh } from "./i18n/zh";
import { pick } from "./i18n/define";
import { common } from "./i18n/messages/common";
import { instructions } from "./i18n/messages/instructions";
import { lines } from "./i18n/messages/lines";
import { setup } from "./i18n/messages/setup";
import { agents } from "./i18n/messages/agents";
import { sessions } from "./i18n/messages/sessions";
import { providers } from "./i18n/messages/providers";
import { requests } from "./i18n/messages/requests";
import { mcp } from "./i18n/messages/mcp";
import { settings } from "./i18n/messages/settings";
import { settingsData } from "./i18n/messages/settings-data";
import { settingsPet } from "./i18n/messages/settings-pet";
import { shell } from "./i18n/messages/shell";
import { network } from "./i18n/messages/network";
import { skills } from "./i18n/messages/skills";
import { cleanup } from "./i18n/messages/cleanup";

export type Locale = "en" | "zh";

const tables = [
  common,
  shell,
  network,
  lines,
  setup,
  providers,
  requests,
  sessions,
  agents,
  mcp,
  skills,
  instructions,
  settings,
  settingsData,
  settingsPet,
  cleanup,
];

const translations: Record<Locale, Record<string, string>> = {
  en: { ...en, ...pick(tables, "en") },
  zh: { ...zh, ...pick(tables, "zh") },
};

export type MessageVars = Record<string, string | number>;

function fill(template: string, vars?: MessageVars): string {
  if (!vars) return template;
  return template.replace(/\{(\w+)\}/g, (raw, name: string) =>
    name in vars ? String(vars[name]) : raw
  );
}

interface I18nContextType {
  locale: Locale;
  setLocale: (l: Locale) => void;
  /// 第二个参数是缺词时的兜底文案，或用来替换 {name} 的变量。
  t: (key: string, fallbackOrVars?: string | MessageVars) => string;
}

const I18nContext = createContext<I18nContextType>({
  locale: "en",
  setLocale: () => {},
  t: (key) => key,
});

export function I18nProvider({ children }: { children: ReactNode }) {
  const [locale, setLocaleState] = useState<Locale>(() => {
    const saved = localStorage.getItem("agentgate_locale");
    if (saved === "zh" || saved === "en") return saved;
    return navigator.language.startsWith("zh") ? "zh" : "en";
  });

  const setLocale = useCallback((l: Locale) => {
    setLocaleState(l);
    localStorage.setItem("agentgate_locale", l);
  }, []);

  const t = useCallback(
    (key: string, fallbackOrVars?: string | MessageVars) => {
      const table = translations[locale];
      const isVars = typeof fallbackOrVars === "object";
      if (Object.prototype.hasOwnProperty.call(table, key)) {
        return fill(table[key], isVars ? fallbackOrVars : undefined);
      }
      return isVars ? key : (fallbackOrVars ?? key);
    },
    [locale]
  );

  useEffect(() => {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
  }, [locale]);

  return (
    <I18nContext.Provider value={{ locale, setLocale, t }}>
      {children}
    </I18nContext.Provider>
  );
}

export function useI18n() {
  return useContext(I18nContext);
}
