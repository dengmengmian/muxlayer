import type { ReactNode } from "react";
import { Navigate, useNavigate, useParams } from "react-router-dom";
import { EXTENSION_SECTIONS } from "@/app/routes";
import { PageHead, Segmented } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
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
  const navigate = useNavigate();
  const params = useParams();
  const section = EXTENSION_SECTIONS.find((key) => key === params.section);
  if (!section) return <Navigate replace to="/extensions/mcp" />;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <PageHead
        title={t("shell.extensions")}
        actions={
          <Segmented
            label={t("shell.extensions")}
            value={section}
            options={EXTENSION_SECTIONS.map(
              (key) => [key, t(`ext.${key}`)] as const
            )}
            onChange={(next) => navigate(`/extensions/${next}`)}
          />
        }
      />
      <div className="flex min-h-0 flex-1">{CONTENT[section]}</div>
    </div>
  );
}
