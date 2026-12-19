import { useLayoutEffect, useRef } from "react";
import { Pencil, Trash2 } from "lucide-react";
import type { ClipboardGroupView } from "@/lib/bindings";
import { GROUP_COLORS, groupColorIndex, groupDotColor } from "./cardUi";

export function defaultGroupName(groups: ClipboardGroupView[]) {
  const names = new Set(groups.map((g) => g.name));
  let name = "未命名";
  for (let n = 2; names.has(name); n++) name = "未命名 " + n;
  return name;
}

export function GroupName({
  id,
  name,
  groups,
  onCancel,
  onSave,
}: {
  id?: string;
  name: string;
  groups: ClipboardGroupView[];
  onCancel: () => void;
  onSave: (name: string) => Promise<void>;
}) {
  const input = useRef<HTMLInputElement>(null);
  const pending = useRef(false);
  const current = groups.find((g) => g.id === id);
  const nextRank = groups[groups.length - 1]?.rank ?? groups.length;
  const color = current
    ? groupDotColor(current)
    : GROUP_COLORS[nextRank % GROUP_COLORS.length]![1];

  useLayoutEffect(() => {
    const field = input.current!;
    field.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    field.focus({ preventScroll: true });
    field.select();
  }, []);

  const commit = async () => {
    if (pending.current) return;
    const value = input.current?.value.trim();
    if (!value || (id && value === name)) return onCancel();
    pending.current = true;
    try {
      await onSave(value);
    } finally {
      pending.current = false;
    }
  };

  return (
    <form
      className="clipboard-chip clipboard-name"
      onSubmit={(event) => {
        event.preventDefault();
        void commit();
      }}
    >
      <span className="clipboard-group-dot" style={{ background: color }} />
      <input
        aria-label="分组名称"
        ref={input}
        defaultValue={name}
        maxLength={48}
        onBlur={() => void commit()}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing || event.keyCode === 229) return;
          if (event.key === "Escape") {
            event.preventDefault();
            pending.current = true;
            onCancel();
          } else if (event.key === "Enter") {
            event.preventDefault();
            void commit();
          }
        }}
      />
    </form>
  );
}

export function GroupActions({
  group,
  onEdit,
  onColor,
}: {
  group: ClipboardGroupView;
  onEdit: (remove: boolean) => void;
  onColor: (index: number) => void;
}) {
  return (
    <>
      <button role="menuitem" onClick={() => onEdit(false)}>
        <Pencil />
        重命名
      </button>
      <button
        role="menuitem"
        className="clipboard-delete"
        onClick={() => onEdit(true)}
      >
        <Trash2 />
        删除分组
      </button>
      <hr />
      <div className="clipboard-colors" role="group" aria-label="分组颜色">
        {GROUP_COLORS.map(([label, color], index) => (
          <button
            key={label}
            role="menuitemradio"
            aria-checked={index === groupColorIndex(group)}
            title={label}
            aria-label={label}
            onClick={() => onColor(index)}
          >
            <span style={{ background: color }} />
          </button>
        ))}
      </div>
    </>
  );
}
