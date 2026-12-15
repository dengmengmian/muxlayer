import { Navigate, NavLink, useParams } from "react-router-dom";
import { SETTING_SECTIONS } from "@/app/routes";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Diagnostics } from "@/pages/Diagnostics";
import { Gateway } from "@/pages/Gateway";
import { PetChat } from "@/pages/PetChat";
import { Settings } from "@/pages/Settings";

function Content({ section, rest }: { section: string; rest: string }) {
  if (section === "gateway") return <Gateway />;
  if (section === "diagnostics") return <Diagnostics />;
  if (section === "pet" && rest === "chat") return <PetChat />;
  return (
    <Settings section={section as Parameters<typeof Settings>[0]["section"]} />
  );
}

export function SettingsHome() {
  const { t } = useI18n();
  const params = useParams();
  const section = SETTING_SECTIONS.find((key) => key === params.section);
  if (!section) return <Navigate replace to="/settings/general" />;

  return (
    <div className="flex min-h-0 flex-1">
      <nav
        aria-label={t("shell.settings")}
        className="flex w-[168px] flex-none flex-col gap-0.5 overflow-y-auto border-r border-border px-2 py-4"
      >
        <h1 className="px-2 pb-3 text-[18px] font-semibold">
          {t("shell.settings")}
        </h1>
        {SETTING_SECTIONS.map((key) => (
          <NavLink
            key={key}
            to={`/settings/${key}`}
            className={({ isActive }) =>
              cn(
                "flex h-8 flex-none items-center rounded-md px-2",
                isActive
                  ? "bg-selected font-semibold"
                  : "text-text-secondary hover:bg-hover"
              )
            }
          >
            {t(`set.${key}`)}
          </NavLink>
        ))}
      </nav>
      <div className="min-w-0 flex-1 overflow-y-auto px-6 py-4">
        <Content section={section} rest={params["*"] ?? ""} />
      </div>
    </div>
  );
}
