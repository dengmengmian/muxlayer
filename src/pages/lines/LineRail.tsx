import { Plus } from "lucide-react";
import { useNavigate } from "react-router-dom";
import { IconButton, Menu, MenuDivider, MenuItem } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { tileInitial, tileTone } from "@/lib/tiles";
import { TONE_TEXT } from "@/components/ui";
import type { LineStatus } from "@/lib/bindings";
import { memberViews, type MemberView } from "./model";
import { useLineText } from "./useLineText";
import type { LineActions } from "./useLineActions";

/// 一条线路画成一根线：请求从左边进来，依次经过首选、备用。
/// 绿色只出现在真有请求经过的那一段。
export function LineRail({
  line,
  now,
  actions,
}: {
  line: LineStatus;
  now: number;
  actions: LineActions;
}) {
  const { t } = useI18n();
  const views = memberViews(line);
  const lastLit = views.reduce(
    (last, view, index) => (view.answering > 0 ? index : last),
    -1
  );
  if (views.length === 0) {
    return (
      <div className="flex items-center gap-2 text-error">
        {t("lines.no_member")}
        <AddMemberMenu line={line} actions={actions} />
      </div>
    );
  }
  return (
    <ol className="flex min-w-0 items-start">
      {views.map((view, index) => (
        <Stop
          key={view.member.provider_id}
          view={view}
          line={line}
          now={now}
          actions={actions}
          isLit={index <= lastLit}
          isLastLit={index === lastLit}
          isEnd={index === views.length - 1}
        />
      ))}
      <li className="flex-none list-none pt-5">
        <AddMemberMenu line={line} actions={actions} />
      </li>
    </ol>
  );
}

function Stop({
  view,
  line,
  now,
  actions,
  isLit,
  isLastLit,
  isEnd,
}: {
  view: MemberView;
  line: LineStatus;
  now: number;
  actions: LineActions;
  isLit: boolean;
  isLastLit: boolean;
  isEnd: boolean;
}) {
  const { t } = useI18n();
  const { member: describe } = useLineText();
  const { member } = view;
  const model = member.model_override;
  return (
    <li
      className={cn(
        "relative min-w-0 flex-1 list-none pr-4 pt-5",
        view.isIdleByMode && "opacity-55"
      )}
    >
      <span
        aria-hidden="true"
        className={cn(
          "absolute left-0 top-[5px] h-0.5",
          isEnd ? "w-2" : "w-full",
          isLit && !isLastLit ? "bg-success" : "bg-border-strong"
        )}
      />
      <span
        aria-hidden="true"
        className={cn(
          "absolute left-0 top-0 h-3 w-3 rounded-full border-2 bg-bg",
          view.tone === "live" && "border-success bg-success",
          view.tone === "bad" && "border-error",
          view.tone === "warn" && "border-warning",
          view.tone === "neutral" && "border-border-strong"
        )}
      />
      <div className="flex min-w-0 items-start gap-3">
        <span
          aria-hidden="true"
          className={cn("tile", `tone-${tileTone(member.provider_name)}`)}
        >
          {tileInitial(member.provider_name)}
        </span>
        <div className="min-w-0">
          <MemberMenu view={view} line={line} actions={actions}>
            {(props) => (
              <button
                type="button"
                {...props}
                className="block max-w-full truncate rounded text-left text-[15px] font-medium leading-snug tracking-[-0.01em] hover:underline"
              >
                {member.provider_name}
              </button>
            )}
          </MemberMenu>
          <div
            className={cn(
              "truncate text-xs tabular-nums",
              TONE_TEXT[view.tone]
            )}
          >
            {describe(view, line, now)}
          </div>
          {model && (
            <div className="truncate font-mono text-xs text-text-muted">
              {model}
            </div>
          )}
        </div>
      </div>
      <span className="sr-only">
        {view.isPreferred ? t("lines.member.preferred") : ""}
      </span>
    </li>
  );
}

export function MemberMenu({
  view,
  line,
  actions,
  children,
}: {
  view: MemberView;
  line: LineStatus;
  actions: LineActions;
  children: React.ComponentProps<typeof Menu>["trigger"];
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { member } = view;
  const pick = (close: () => void, action: () => void) => () => {
    close();
    action();
  };
  return (
    <Menu
      label={t("lines.member_actions", { name: member.provider_name })}
      trigger={children}
    >
      {(close) => (
        <>
          <MenuItem
            disabled={
              view.isPreferred || line.profile.selection_strategy !== "priority"
            }
            onClick={pick(close, () => void actions.setPreferred(line, member))}
          >
            {t("lines.set_preferred")}
          </MenuItem>
          <MenuItem
            onClick={pick(close, () => actions.editConditions(line, member))}
          >
            {t("lines.conditions")}
          </MenuItem>
          {member.state === "cooling_down" && (
            <MenuItem
              onClick={pick(close, () => void actions.restoreNow(member))}
            >
              {t("lines.retry_now")}
            </MenuItem>
          )}
          <MenuDivider />
          <MenuItem
            onClick={pick(close, () =>
              navigate(
                `/providers?id=${encodeURIComponent(member.provider_id)}`
              )
            )}
          >
            {t("lines.open_provider")}
          </MenuItem>
          <MenuItem
            danger
            onClick={pick(close, () => actions.removeMember(line, member))}
          >
            {t("lines.remove")}
          </MenuItem>
        </>
      )}
    </Menu>
  );
}

export function AddMemberMenu({
  line,
  actions,
}: {
  line: LineStatus;
  actions: LineActions;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const missing = actions.providers.filter(
    (p) => !line.members.some((m) => m.provider_id === p.id)
  );
  return (
    <Menu
      label={t("lines.add_member")}
      trigger={(props) => (
        <IconButton {...props} icon={Plus} label={t("lines.add_member")} />
      )}
    >
      {(close) => (
        <>
          {missing.length === 0 && (
            <p className="px-2.5 py-1.5 text-text-secondary">
              {t("lines.all_added")}
            </p>
          )}
          {missing.map((provider) => (
            <MenuItem
              key={provider.id}
              onClick={() => {
                close();
                void actions.addMember(line, provider.id);
              }}
            >
              {provider.name}
            </MenuItem>
          ))}
          <MenuDivider />
          <MenuItem
            onClick={() => {
              close();
              navigate("/providers?new=1");
            }}
          >
            {t("lines.new_provider")}
          </MenuItem>
        </>
      )}
    </Menu>
  );
}
