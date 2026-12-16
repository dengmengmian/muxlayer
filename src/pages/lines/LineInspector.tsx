import { useEffect, useState } from "react";
import { ChevronDown, ChevronUp, MoreHorizontal } from "lucide-react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Cost,
  Button,
  Dialog,
  Dot,
  Field,
  IconButton,
  InspectorSection,
  Menu,
  MenuItem,
  Notice,
  Segmented,
  TONE_TEXT,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useLines } from "@/store/lines";
import { tileInitial, tileTone } from "@/lib/tiles";
import type {
  LineStatus,
  RouteProfileStats,
  RouteTemplateRollback,
} from "@/lib/bindings";
import { memberViews, nowMessage, type LineGroup } from "./model";
import { AddMemberMenu, MemberMenu } from "./LineRail";
import { TemplateDialog } from "./TemplateDialog";
import { useLineText } from "./useLineText";
import { latestLine, type LineActions } from "./useLineActions";

const STATS_DAYS = 7;

export function LineInspector({
  group,
  planId,
  now,
  actions,
  onSelectPlan,
  onClose,
}: {
  group: LineGroup;
  planId: string | null;
  now: number;
  actions: LineActions;
  onSelectPlan: (id: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { protocol } = useLineText();
  const line =
    group.plans.find((p) => p.profile.id === planId) ??
    group.current ??
    group.plans[0];
  const [name, setName] = useState(line?.profile.name ?? "");
  useEffect(() => {
    setName(line?.profile.name ?? "");
  }, [line?.profile.id, line?.profile.name]);
  if (!line) return null;
  const trimmed = name.trim();
  const isNameDirty = trimmed !== "" && trimmed !== line.profile.name;
  const save = async () => {
    if (!isNameDirty) {
      onClose();
      return;
    }
    const isSaved = await actions.change(() =>
      api.updateRouteProfile(
        line.profile.id,
        { name: trimmed },
        line.profile.version
      )
    );
    if (isSaved) onClose();
  };
  return (
    <Dialog
      open
      wide
      title={t("lines.editor_title", { name: protocol(group.protocol) })}
      onClose={onClose}
      locked={actions.busy}
      footer={
        <>
          <Button onClick={onClose} disabled={actions.busy}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={actions.busy}
            onClick={() => void save()}
          >
            {t("lines.save_route")}
          </Button>
        </>
      }
    >
      <label className="flex flex-col gap-1.5 text-text-secondary">
        {t("lines.plan_name_field")}
        <input
          className="form-input"
          value={name}
          disabled={actions.busy}
          onChange={(event) => setName(event.target.value)}
        />
      </label>
      <NowSection line={line} now={now} />
      <ModeSection line={line} actions={actions} />
      <OrderSection line={line} now={now} actions={actions} />
      <WeekSection line={line} />
      <PlansSection
        group={group}
        selected={line}
        actions={actions}
        onSelect={onSelectPlan}
      />
    </Dialog>
  );
}

function NowSection({ line, now }: { line: LineStatus; now: number }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { ago } = useLineText();
  if (!line.is_effective) {
    return (
      <div className="pt-1">
        <Notice>{t("lines.editing_inactive")}</Notice>
      </div>
    );
  }
  const current = nowMessage(line);
  const {
    last_answer: answer,
    last_switch: switched,
    last_failure: failed,
  } = line;
  const openRequest = (id: string) =>
    navigate(`/requests?request=${encodeURIComponent(id)}`);
  return (
    <div className="flex flex-col gap-1.5 pt-1">
      <p className={cn("flex items-center gap-2", TONE_TEXT[current.tone])}>
        <Dot tone={current.tone} />
        {t(...current.message)}
      </p>
      <p className="text-text-secondary">
        {answer ? (
          <button
            type="button"
            className="link text-left"
            onClick={() => openRequest(answer.request_id)}
          >
            {t("lines.now.last", {
              provider: answer.provider ?? "—",
              time: ago(answer.timestamp, now),
            })}
          </button>
        ) : (
          t("lines.now.never")
        )}
      </p>
      {line.expected && line.expected.reason !== "preferred" && (
        <p className="text-text-secondary">
          {t(
            `lines.why.${
              line.profile.primary_provider_id
                ? line.expected.reason
                : "no_preference"
            }`,
            {
              preferred:
                line.profile.primary_provider_name ?? t("lines.nobody"),
            }
          )}
          {t("cond.join")}
          {t("lines.now.next", { provider: line.expected.provider_name })}
        </p>
      )}
      {switched && (
        <button
          type="button"
          className="link text-left text-xs"
          onClick={() => openRequest(switched.request_id)}
        >
          {t("lines.switched", {
            time: ago(switched.timestamp, now),
            from: switched.abandoned_providers.join("、"),
            to: switched.provider ?? "—",
            why: switched.failure_kind
              ? t(`fail.${switched.failure_kind}`)
              : t("lines.view_request"),
          })}
        </button>
      )}
      {failed && (
        <button
          type="button"
          className="link text-left text-xs text-error"
          onClick={() => openRequest(failed.request_id)}
        >
          {t("lines.member.failing", {
            why: t(`fail.${failed.failure_kind ?? "other"}`),
          })}
          {t("cond.join")}
          {ago(failed.timestamp, now)}
        </button>
      )}
    </div>
  );
}

function ModeSection({
  line,
  actions,
}: {
  line: LineStatus;
  actions: LineActions;
}) {
  const { t } = useI18n();
  const { profile } = line;
  const isFailover = profile.mode === "failover";
  return (
    <InspectorSection title={t("lines.mode")} flush>
      <Segmented
        label={t("lines.mode")}
        value={isFailover ? "failover" : "manual"}
        disabled={actions.busy}
        options={[
          ["manual", t("lines.mode.manual")],
          ["failover", t("lines.mode.failover")],
        ]}
        onChange={(mode) =>
          void actions.change(() =>
            api.setRouteProfileMode(profile.id, mode, profile.version)
          )
        }
      />
      <p className="text-xs text-text-secondary">
        {t(isFailover ? "lines.mode.failover_hint" : "lines.mode.manual_hint")}
      </p>
      {isFailover && (
        <div className="flex flex-wrap items-center gap-3">
          <span className="flex-none text-text-secondary">
            {t("lines.strategy")}
          </span>
          <Segmented
            label={t("lines.strategy")}
            value={profile.selection_strategy}
            disabled={actions.busy}
            options={["priority", "cheapest", "fastest"].map((value) => [
              value,
              t(`lines.strategy.${value}`),
            ])}
            onChange={(next) =>
              void actions.change(() =>
                api.updateRouteProfile(
                  profile.id,
                  { selection_strategy: next },
                  profile.version
                )
              )
            }
          />
        </div>
      )}
    </InspectorSection>
  );
}

function OrderSection({
  line,
  now,
  actions,
}: {
  line: LineStatus;
  now: number;
  actions: LineActions;
}) {
  const { t } = useI18n();
  const { member: describe } = useLineText();
  const views = memberViews(line);
  const missing = actions.providers.filter(
    (provider) => !line.members.some((m) => m.provider_id === provider.id)
  );
  return (
    <InspectorSection
      title={t("lines.order")}
      flush
      action={<AddMemberMenu line={line} actions={actions} />}
    >
      {views.length === 0 && (
        <p className="text-error">{t("lines.no_member")}</p>
      )}
      <ol className="flex flex-col">
        {views.map((view, index) => {
          const { member } = view;
          return (
            <li
              key={member.provider_id}
              className="flex min-h-12 items-center gap-2 border-b border-border py-1.5 last:border-0"
            >
              <span className="w-4 flex-none text-center tabular-nums text-text-muted">
                {index + 1}
              </span>
              <span
                aria-hidden="true"
                className={cn(
                  "tile tile-sm",
                  `tone-${tileTone(member.provider_name)}`
                )}
              >
                {tileInitial(member.provider_name)}
              </span>
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium">
                  {member.provider_name}
                </div>
                <div className={cn("truncate text-xs", TONE_TEXT[view.tone])}>
                  {describe(view, line, now)}
                </div>
              </div>
              <Button
                kind="ghost"
                className="h-7 min-h-0 px-2 text-xs"
                disabled={actions.busy}
                onClick={() => actions.editConditions(line, member)}
              >
                {t("lines.condition_btn")}
              </Button>
              <IconButton
                icon={ChevronUp}
                label={t("lines.move_up", { name: member.provider_name })}
                disabled={index === 0 || actions.busy}
                onClick={() => void actions.move(line, index, -1)}
              />
              <IconButton
                icon={ChevronDown}
                label={t("lines.move_down", { name: member.provider_name })}
                disabled={index === views.length - 1 || actions.busy}
                onClick={() => void actions.move(line, index, 1)}
              />
              <MemberMenu view={view} line={line} actions={actions}>
                {(props) => (
                  <IconButton
                    {...props}
                    icon={MoreHorizontal}
                    label={t("lines.member_actions", {
                      name: member.provider_name,
                    })}
                  />
                )}
              </MemberMenu>
            </li>
          );
        })}
      </ol>
      {missing.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 pt-1">
          {missing.map((provider) => (
            <Button
              key={provider.id}
              kind="ghost"
              className="h-7 min-h-0 px-2 text-xs"
              disabled={actions.busy}
              onClick={() => void actions.addMember(line, provider.id)}
            >
              + {provider.name}
            </Button>
          ))}
        </div>
      )}
    </InspectorSection>
  );
}

function WeekSection({ line }: { line: LineStatus }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [stats, setStats] = useState<RouteProfileStats | null>(null);
  const [error, setError] = useState<string | null>(null);
  const lastRequest =
    line.last_answer?.request_id ?? line.last_failure?.request_id;
  useEffect(() => {
    let isCurrent = true;
    api
      .aggregateRouteProfileStats(STATS_DAYS)
      .then((all) => {
        if (!isCurrent) return;
        setStats(
          all.find((s) => s.route_profile_id === line.profile.id) ?? null
        );
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [line.profile.id, lastRequest]);

  const count = stats?.request_count ?? 0;
  const cells = [
    ["lines.week.requests", String(count)],
    [
      "lines.week.success",
      count ? `${Math.round((stats?.success_rate ?? 0) * 100)}%` : "—",
    ],
    [
      "lines.week.latency",
      count ? `${((stats?.avg_latency_ms ?? 0) / 1000).toFixed(1)} s` : "—",
    ],
    [
      "lines.week.cost",
      stats ? (
        <Cost
          key="cost"
          cost={stats.cost}
          calls={count}
          unpriced={stats.unpriced_count ?? 0}
        />
      ) : (
        "—"
      ),
    ],
  ] as const;
  return (
    <InspectorSection
      title={t("lines.week")}
      flush
      action={
        <button
          type="button"
          className="link text-xs"
          onClick={() => navigate(`/requests?line=${line.profile.id}`)}
        >
          {t("lines.view_requests")}
        </button>
      }
    >
      {error ? (
        <p className="text-error">{error}</p>
      ) : (
        <dl className="grid grid-cols-4 gap-2 tabular-nums">
          {cells.map(([key, value]) => (
            <div key={key} className="flex min-w-0 flex-col-reverse">
              <dt className="text-xs text-text-muted">{t(key)}</dt>
              <dd className="font-semibold">{value}</dd>
            </div>
          ))}
        </dl>
      )}
    </InspectorSection>
  );
}

function PlansSection({
  group,
  selected,
  actions,
  onSelect,
}: {
  group: LineGroup;
  selected: LineStatus;
  actions: LineActions;
  onSelect: (id: string) => void;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const refresh = useLines((s) => s.refresh);
  const [confirm, confirmDialog] = useConfirm();
  const [naming, setNaming] = useState<LineStatus | "new" | null>(null);
  const [isTemplateOpen, setTemplateOpen] = useState(false);
  const [rollback, setRollback] = useState<RouteTemplateRollback | null>(null);
  const { id, version } = selected.profile;

  useEffect(() => {
    let isCurrent = true;
    api
      .getRouteTemplateRollback(id)
      .then((value) => isCurrent && setRollback(value))
      .catch(() => isCurrent && setRollback(null));
    return () => {
      isCurrent = false;
    };
  }, [id, version]);

  const activate = (plan: LineStatus) =>
    confirm({
      title: t("lines.plan_use_title", { name: plan.profile.name }),
      body: t("lines.plan_use_body", {
        line: lineName(group.protocol),
        provider: plan.profile.primary_provider_name ?? t("lines.nobody"),
      }),
      confirmLabel: t("lines.plan_use"),
      run: async () => {
        await api.setDefaultRouteProfile(plan.profile.id, plan.profile.version);
        await refresh();
      },
    });
  const remove = (plan: LineStatus) =>
    confirm({
      title: t("lines.plan_delete_title", { name: plan.profile.name }),
      body: t("lines.plan_delete_body"),
      confirmLabel: t("lines.plan_delete"),
      danger: true,
      run: async () => {
        await api.deleteRouteProfile(plan.profile.id, plan.profile.version);
        await refresh();
      },
    });
  const undoTemplate = () =>
    confirm({
      title: t("lines.template_undo_title"),
      body: (
        <div className="flex flex-col gap-2">
          <p>{t("lines.template_undo_body")}</p>
          {rollback?.changed_since_apply !== false && (
            <Notice tone="warn">{t("lines.template_undo_changed")}</Notice>
          )}
        </div>
      ),
      confirmLabel: t("lines.template_undo"),
      run: async () => {
        await api.rollbackRouteTemplate(id, true);
        await refresh();
      },
    });

  return (
    <InspectorSection title={t("lines.plans")} flush>
      <p className="text-xs text-text-secondary">{t("lines.plans_hint")}</p>
      <ul className="flex flex-col">
        {group.plans.map((plan) => (
          <li key={plan.profile.id} className="flex items-center gap-1">
            <button
              type="button"
              aria-current={plan === selected}
              onClick={() => onSelect(plan.profile.id)}
              className={cn(
                "flex min-h-8 min-w-0 flex-1 items-center gap-2 rounded-md px-2 text-left hover:bg-hover",
                plan === selected && "bg-selected"
              )}
            >
              <span className="truncate">{plan.profile.name}</span>
              {plan.is_effective && (
                <span className="flex-none text-xs text-text-muted">
                  {t("lines.plan_active")}
                </span>
              )}
            </button>
            <Menu
              label={t("lines.plan_actions", { name: plan.profile.name })}
              trigger={(props) => (
                <IconButton
                  {...props}
                  icon={MoreHorizontal}
                  label={t("lines.plan_actions", { name: plan.profile.name })}
                />
              )}
            >
              {(close) => (
                <>
                  <MenuItem
                    disabled={plan.is_effective}
                    onClick={() => {
                      close();
                      activate(plan);
                    }}
                  >
                    {t("lines.plan_use")}
                  </MenuItem>
                  <MenuItem
                    onClick={() => {
                      close();
                      setNaming(plan);
                    }}
                  >
                    {t("lines.plan_rename")}
                  </MenuItem>
                  <MenuItem
                    danger
                    disabled={plan.profile.is_default}
                    onClick={() => {
                      close();
                      remove(plan);
                    }}
                  >
                    {t("lines.plan_delete")}
                  </MenuItem>
                </>
              )}
            </Menu>
          </li>
        ))}
      </ul>
      <div className="flex flex-wrap gap-2">
        <Button onClick={() => setNaming("new")}>{t("lines.plan_new")}</Button>
        <Button onClick={() => setTemplateOpen(true)}>
          {t("lines.template")}
        </Button>
        {rollback && (
          <Button onClick={undoTemplate}>{t("lines.template_undo")}</Button>
        )}
      </div>
      {naming && (
        <PlanNameDialog
          plan={naming === "new" ? null : naming}
          protocol={group.protocol}
          actions={actions}
          onCreated={onSelect}
          onClose={() => setNaming(null)}
        />
      )}
      {isTemplateOpen && (
        <TemplateDialog
          profileId={id}
          providers={actions.providers}
          onClose={() => setTemplateOpen(false)}
          onApplied={() => {
            setTemplateOpen(false);
            void refresh();
          }}
        />
      )}
      {confirmDialog}
    </InspectorSection>
  );
}

function PlanNameDialog({
  plan,
  protocol,
  actions,
  onCreated,
  onClose,
}: {
  plan: LineStatus | null;
  protocol: string;
  actions: LineActions;
  onCreated: (id: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(plan?.profile.name ?? "");
  const [version, setVersion] = useState(plan?.profile.version ?? "");
  const trimmed = name.trim();
  const save = async () => {
    const isDone = await actions.change(
      async () => {
        if (plan) {
          await api.updateRouteProfile(
            plan.profile.id,
            { name: trimmed },
            version
          );
          return;
        }
        const created = await api.createRouteProfile({
          name: trimmed,
          input_protocol: protocol,
        });
        onCreated(created.id);
      },
      plan ? undefined : t("lines.plan_created")
    );
    if (isDone) onClose();
    else if (plan) setVersion(latestLine(plan).profile.version);
  };
  return (
    <Dialog
      open
      title={t(plan ? "lines.plan_rename_title" : "lines.plan_new")}
      onClose={onClose}
      locked={actions.busy}
      footer={
        <>
          <Button onClick={onClose} disabled={actions.busy}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={actions.busy}
            disabled={!trimmed}
            onClick={() => void save()}
          >
            {t(plan ? "lines.plan_save" : "lines.plan_create")}
          </Button>
        </>
      }
    >
      <Field label={t("lines.plan_name")}>
        {({ id }) => (
          <input
            id={id}
            className="form-input w-full"
            value={name}
            data-autofocus
            onChange={(event) => setName(event.target.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.nativeEvent.isComposing)
                return;
              if (trimmed) void save();
            }}
          />
        )}
      </Field>
    </Dialog>
  );
}
