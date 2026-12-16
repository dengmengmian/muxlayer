import { ChevronDown, ShieldAlert } from "lucide-react";
import { Button, Menu, MenuItem, Tag, useConfirm } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { ApprovalChoice, LiveApproval } from "@/lib/bindings";
import type { LiveSession } from "./useLiveSession";

/// 有人在等批准。选项只来自后端；会长期生效的单独放一组，点了还要再确认一次。
export function ApprovalCard({
  approval,
  session,
}: {
  approval: LiveApproval;
  session: LiveSession;
}) {
  const { t } = useI18n();
  const [ask, dialog] = useConfirm();
  const what = approval.summary || approval.tool;
  const isBusy = session.busy !== null;
  const isSubmitting = session.busy === "approval";
  const direct = approval.choices.filter((c) => !c.requires_confirmation);
  const lasting = approval.choices.filter((c) => c.requires_confirmation);

  const confirmLasting = (choice: ApprovalChoice) => {
    const scope = choice.decision === "approve_project" ? "project" : "always";
    ask({
      title: t(`sess.approval.confirm_${scope}`),
      body: (
        <div className="flex flex-col gap-2.5">
          <Command approval={approval} />
          <p>{t(`sess.approval.confirm_${scope}_body`)}</p>
        </div>
      ),
      confirmLabel: t("sess.approval.confirm_yes"),
      run: async () => {
        await session.approve(approval.request_id, choice.decision, true);
      },
    });
  };

  return (
    <section
      aria-label={t("sess.approval.title")}
      className="flex max-h-[50%] flex-none flex-col gap-2.5 overflow-y-auto border-l-[3px] border-l-warning bg-warning-soft px-5 py-4"
    >
      <div className="flex flex-wrap items-center gap-2">
        <ShieldAlert
          aria-hidden="true"
          className="h-4 w-4 flex-none text-warning"
        />
        <h2 className="min-w-0 flex-1 font-semibold text-warning">
          {what
            ? t("sess.approval.title_what", { what })
            : t("sess.approval.title")}
        </h2>
        {approval.risks.map((risk) => (
          <Tag key={risk} tone="warn">
            {risk}
          </Tag>
        ))}
      </div>
      <Command approval={approval} />
      <div className="flex flex-wrap gap-2">
        {direct.map(({ decision }) => (
          <Button
            key={decision}
            kind={decision === "approve_once" ? "primary" : "default"}
            disabled={isBusy}
            busy={isSubmitting && decision === "approve_once"}
            onClick={() =>
              void session.approve(approval.request_id, decision, false)
            }
          >
            {t(`sess.approval.${decision}`)}
          </Button>
        ))}
        {lasting.length > 0 && (
          <Menu
            label={t("sess.approval.lasting")}
            trigger={(props) => (
              <button
                type="button"
                className="btn"
                data-kind="ghost"
                disabled={isBusy}
                {...props}
              >
                {t("sess.approval.lasting")}
                <ChevronDown aria-hidden="true" className="h-3.5 w-3.5" />
              </button>
            )}
          >
            {(close) =>
              lasting.map((choice) => (
                <MenuItem
                  key={choice.decision}
                  onClick={() => {
                    close();
                    confirmLasting(choice);
                  }}
                >
                  {t(`sess.approval.${choice.decision}`)}
                </MenuItem>
              ))
            }
          </Menu>
        )}
      </div>
      {dialog}
    </section>
  );
}

function Command({ approval }: { approval: LiveApproval }) {
  if (!approval.command) return null;
  return (
    <pre className="max-h-40 flex-none overflow-auto whitespace-pre-wrap rounded-md bg-card px-3 py-2 font-mono text-xs text-text-primary [overflow-wrap:anywhere]">
      {approval.command}
    </pre>
  );
}
