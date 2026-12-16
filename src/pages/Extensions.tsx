import type { ReactNode } from "react";
import { Navigate, NavLink, useParams } from "react-router-dom";
import { EXTENSION_SECTIONS } from "@/app/routes";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Instructions } from "@/pages/Instructions";
import { Mcp } from "@/pages/Mcp";
import { Skills } from "@/pages/Skills";

type Section = (typeof EXTENSION_SECTIONS)[number];

const CONTENT: Record<Section, ReactNode> = {
  mcp: <Mcp />,
  skills: <Skills />,
  instructions: <Instructions />,
};

export function Extensions() {
  const { t } = useI18n();
  const params = useParams();
  const section = EXTENSION_SECTIONS.find((key) => key === params.section);
  if (!section) return <Navigate replace to="/extensions/mcp" />;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none px-8 pt-5">
        <nav aria-label={t("shell.extensions")} className="segments">
          {EXTENSION_SECTIONS.map((key) => (
            <NavLink
              key={key}
              to={`/extensions/${key}`}
              className={cn("text-sm", key === section && "font-medium")}
            >
              {t(`ext.${key}`)}
            </NavLink>
          ))}
        </nav>
      </div>
      <div className="flex min-h-0 flex-1">{CONTENT[section]}</div>
    </div>
  );
}
