import { Navigate, NavLink, useParams } from "react-router-dom";
import { SETTING_SECTIONS } from "@/app/routes";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { PetChat } from "@/pages/PetChat";
import { About } from "@/pages/settings/About";
import { Data } from "@/pages/settings/Data";
import { General } from "@/pages/settings/General";
import { PetSettings } from "@/pages/settings/PetSettings";
import { Rules } from "@/pages/settings/Rules";
import { Security } from "@/pages/settings/Security";

type Section = (typeof SETTING_SECTIONS)[number];

const CONTENT: Record<Section, () => React.ReactNode> = {
  general: General,
  rules: Rules,
  security: Security,
  data: Data,
  pet: PetSettings,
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
    <div className="flex min-h-0 flex-1 flex-col">
      {!isPetChat && (
        <div className="flex-none px-[34px]">
          <nav
            aria-label={t("shell.settings")}
            className="flex flex-wrap gap-x-6 border-b border-border"
          >
            {SETTING_SECTIONS.map((key) => (
              <NavLink
                key={key}
                to={`/settings/${key}`}
                className={({ isActive }) =>
                  cn(
                    "flex h-[42px] flex-none items-center border-b-2 border-transparent text-sm text-text-secondary hover:text-text-primary",
                    isActive && "border-accent font-semibold text-accent"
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
        className="min-w-0 flex-1 overflow-y-auto px-[34px] py-5 [scrollbar-gutter:stable]"
      >
        <div className={isPetChat ? "h-full max-w-[900px]" : "max-w-[900px]"}>
          <Content />
        </div>
      </div>
    </div>
  );
}
