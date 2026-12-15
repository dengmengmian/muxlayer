import { useState, type ReactNode } from "react";
import { Ellipsis, X } from "lucide-react";
import * as api from "@/lib/api";
import {
  IconButton,
  Menu,
  MenuDivider,
  MenuItem,
  Notice,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { SyncResult } from "@/lib/bindings";

const IMPORTS = [
  ["Claude Code", api.syncClaudeSessions],
  ["Codex", api.syncCodexSessions],
  ["Gemini CLI", api.syncGeminiSessions],
] as const;

type Outcome =
  | { tool: string; result: SyncResult }
  | { tool: string; error: string };

/// 整页级的操作：从工具自己的日志补录用量、清空记录。
export function useRecordActions(onChanged: () => void): {
  menu: ReactNode;
  notice: ReactNode;
  dialog: ReactNode;
} {
  const { t } = useI18n();
  const [ask, dialog] = useConfirm();
  const [running, setRunning] = useState<string | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);

  const sync = async (tool: string, run: () => Promise<SyncResult>) => {
    setRunning(tool);
    setOutcome(null);
    try {
      setOutcome({ tool, result: await run() });
      onChanged();
    } catch (reason) {
      setOutcome({ tool, error: (reason as api.AppError).message });
    } finally {
      setRunning(null);
    }
  };

  const clear = () =>
    ask({
      title: t("req.clear_title"),
      body: t("req.clear_body"),
      confirmLabel: t("req.clear"),
      danger: true,
      run: async () => {
        await api.clearRequestLogs();
        onChanged();
      },
    });

  const menu = (
    <Menu
      label={t("ui.more")}
      width={280}
      trigger={(props) => (
        <IconButton
          label={t("ui.more")}
          icon={Ellipsis}
          busy={running !== null}
          {...props}
        />
      )}
    >
      {(close) => (
        <>
          <p className="px-2.5 py-1.5 text-xs text-text-muted">
            {t("req.import_note")}
          </p>
          {IMPORTS.map(([tool, run]) => (
            <MenuItem
              key={tool}
              onClick={() => {
                close();
                void sync(tool, run);
              }}
            >
              {t("req.import", { tool })}
            </MenuItem>
          ))}
          <MenuDivider />
          <MenuItem
            danger
            onClick={() => {
              close();
              clear();
            }}
          >
            {t("req.clear_open")}
          </MenuItem>
        </>
      )}
    </Menu>
  );

  const notice = outcome && (
    <Notice
      tone={toneOf(outcome)}
      action={
        <IconButton
          label={t("ui.close")}
          icon={X}
          onClick={() => setOutcome(null)}
        />
      }
    >
      {"error" in outcome
        ? t("req.import_failed", { tool: outcome.tool, error: outcome.error })
        : outcome.result.files_scanned === 0
          ? t("req.import_nothing", { tool: outcome.tool })
          : t("req.import_done", {
              tool: outcome.tool,
              files: outcome.result.files_scanned,
              imported: outcome.result.imported,
              skipped: outcome.result.skipped,
            })}
      {"result" in outcome && outcome.result.errors.length > 0 && (
        <details>
          <summary>
            {t("req.import_errors", { n: outcome.result.errors.length })}
          </summary>
          <ul className="text-xs">
            {outcome.result.errors.map((error, index) => (
              <li key={index}>{error}</li>
            ))}
          </ul>
        </details>
      )}
    </Notice>
  );
  return { menu, notice, dialog };
}

function toneOf(outcome: Outcome) {
  if ("error" in outcome) return "bad";
  return outcome.result.errors.length > 0 ? "warn" : "neutral";
}
