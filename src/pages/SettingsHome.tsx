import { Navigate, NavLink, useParams } from "react-router-dom";
import { SETTING_SECTIONS } from "@/app/routes";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { PetChat } from "@/pages/PetChat";
import { About } from "@/pages/settings/About";
import { ClipboardSettings } from "@/pages/settings/ClipboardSettings";
import { Data } from "@/pages/settings/Data";
import { General } from "@/pages/settings/General";
import { PetSettings } from "@/pages/settings/PetSettings";
import { Rules } from "@/pages/settings/Rules";
import { ScreenshotSettings } from "@/pages/settings/ScreenshotSettings";
import { Security } from "@/pages/settings/Security";

type Section = (typeof SETTING_SECTIONS)[number];

const CONTENT: Record<Section, () => React.ReactNode> = {
  general: General,
  rules: Rules,
  security: Security,
  data: Data,
  pet: PetSettings,
  clipboard: ClipboardSettings,
  screenshot: __SCREENSHOT_ENABLED__ ? ScreenshotSettings : General,
  about: About,
};

export function SettingsHome() {
  const { t } = useI18n();
  const params = useParams();
  const section = SETTING_SECTIONS.find((key) => key === params.section);
  if (!section) return <Navigate replace to="/settings/general" />;

  const isPetChat = section === "pet" && params["*"] === "chat";
  const Content = isPetChat ? PetChat : CONTENT[section];
  return (
    <div className="flex min-h-0 flex-1 @max-[840px]/main:flex-col">
      {!isPetChat && (
        <div className="w-44 flex-none border-r border-border px-3 py-5 @max-[840px]/main:w-full @max-[840px]/main:border-r-0 @max-[840px]/main:pb-0">
          <nav
            aria-label={t("shell.settings")}
            className="flex flex-col gap-1 @max-[840px]/main:flex-row @max-[840px]/main:flex-wrap"
          >
            {SETTING_SECTIONS.map((key) => (
              <NavLink
                key={key}
                to={`/settings/${key}`}
                className={({ isActive }) =>
                  cn(
                    "flex h-8 items-center rounded-md px-3 text-sm text-text-secondary hover:bg-hover",
                    isActive &&
                      "bg-hover font-medium text-accent shadow-hairline"
                  )
                }
              >
                {t(`set.${key}`)}
              </NavLink>
            ))}
          </nav>
        </div>
      )}
      <div
        key={section}
        className="min-w-0 flex-1 overflow-y-auto px-8 py-6 [scrollbar-gutter:stable]"
      >
        <div
          className={
            isPetChat
              ? "h-full mx-auto w-full max-w-[800px]"
              : "mx-auto w-full max-w-[800px]"
          }
        >
          <Content />
        </div>
      </div>
    </div>
  );
}
