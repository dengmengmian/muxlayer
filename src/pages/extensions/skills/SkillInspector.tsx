import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Inspector,
  InspectorSection,
  Notice,
  Switch,
  useConfirm,
} from "@/components/ui";
import { useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import type { Skill } from "@/lib/bindings";

const CLIENT_NAMES: Partial<Record<string, string>> = {
  claude_code: "Claude Code",
  claude_desktop: "Claude Desktop",
  codex: "Codex",
  opencode: "OpenCode",
  gemini: "Gemini CLI",
};

export function SkillInspector({
  skill,
  sourceName,
  isBusy,
  onToggle,
  onDeleted,
  onClose,
}: {
  skill: Skill;
  sourceName: string;
  isBusy: boolean;
  onToggle: (isOn: boolean) => void;
  onDeleted: () => Promise<void>;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const files = useFiles();
  const [ask, confirmDialog] = useConfirm();

  const askDelete = () =>
    ask({
      title: t("skills.delete_title", { name: skill.name }),
      body: skill.link_target
        ? t("skills.delete_link_body", {
            path: skill.path,
            target: skill.link_target,
          })
        : t("skills.delete_body", { path: skill.path }),
      confirmLabel: t("skills.delete_run"),
      danger: true,
      run: async () => {
        const isDeleted = await api.deleteSkill(skill.source, skill.id);
        toast(
          isDeleted ? "success" : "warning",
          t(isDeleted ? "skills.deleted" : "skills.gone", { name: skill.name })
        );
        await onDeleted();
      },
    });

  return (
    <Inspector title={skill.name} subtitle={sourceName} onClose={onClose}>
      <div className="flex flex-col gap-3 px-5 pb-3.5">
        <p className="[overflow-wrap:anywhere]">
          {skill.description || t("skills.detail.no_description")}
        </p>
        {skill.read_error && (
          <Notice tone="bad">
            {t("skills.broken")}：{skill.read_error}
          </Notice>
        )}
        <div className="flex items-center gap-2">
          <span className="flex-1">{t("skills.detail.state")}</span>
          <Switch
            label={t("skills.toggle", { name: skill.name })}
            checked={skill.enabled}
            disabled={isBusy}
            onChange={onToggle}
          />
        </div>
      </div>
      <InspectorSection title={t("skills.detail.clients")}>
        <p className="text-text-secondary">
          {skill.applicable_clients
            .map((client) => CLIENT_NAMES[client] ?? client)
            .join("、") || t("skills.detail.unknown_client")}
        </p>
      </InspectorSection>
      <InspectorSection title={t("skills.detail.path")}>
        <p className="break-all font-mono text-xs">{skill.path}</p>
        {skill.link_target && (
          <>
            <p className="text-text-secondary">{t("skills.detail.link")}</p>
            <p className="break-all font-mono text-xs">{skill.link_target}</p>
            <p className="text-xs text-text-secondary">
              {t("skills.detail.link_hint")}
            </p>
          </>
        )}
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => void files.reveal(skill.path)}>
            {t("skills.reveal")}
          </Button>
          <Button kind="danger" onClick={askDelete}>
            {t("skills.delete")}
          </Button>
        </div>
      </InspectorSection>
      {confirmDialog}
    </Inspector>
  );
}
