export interface DiffLine {
  kind: "same" | "added" | "removed";
  text: string;
}

/// 超过这个规模就不逐行找对应关系，直接显示整段替换，避免界面卡住。
const MAX_CELLS = 4_000_000;

/// 逐行比较：从 before 变成 after 去掉了哪些行、加了哪些行。
export function lineDiff(before: string, after: string): DiffLine[] {
  const a = before.split("\n");
  const b = after.split("\n");
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head += 1;
  let tail = 0;
  while (
    tail < a.length - head &&
    tail < b.length - head &&
    a[a.length - 1 - tail] === b[b.length - 1 - tail]
  ) {
    tail += 1;
  }
  const same = (text: string): DiffLine => ({ kind: "same", text });
  return [
    ...a.slice(0, head).map(same),
    ...middleDiff(
      a.slice(head, a.length - tail),
      b.slice(head, b.length - tail)
    ),
    ...a.slice(a.length - tail).map(same),
  ];
}

function middleDiff(a: string[], b: string[]): DiffLine[] {
  const removed = a.map((text): DiffLine => ({ kind: "removed", text }));
  const added = b.map((text): DiffLine => ({ kind: "added", text }));
  if (a.length * b.length === 0 || a.length * b.length > MAX_CELLS) {
    return [...removed, ...added];
  }
  // common[i][j] = a 从 i 起、b 从 j 起最多能对上多少行。
  const width = b.length + 1;
  const common = new Uint32Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      common[i * width + j] =
        a[i] === b[j]
          ? common[(i + 1) * width + j + 1] + 1
          : Math.max(common[(i + 1) * width + j], common[i * width + j + 1]);
    }
  }
  const lines: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      lines.push({ kind: "same", text: a[i] });
      i += 1;
      j += 1;
    } else if (common[(i + 1) * width + j] >= common[i * width + j + 1]) {
      lines.push(removed[i]);
      i += 1;
    } else {
      lines.push(added[j]);
      j += 1;
    }
  }
  return [...lines, ...removed.slice(i), ...added.slice(j)];
}

export type DiffBlock =
  | { kind: "lines"; lines: DiffLine[] }
  | { kind: "skipped"; count: number };

/// 改动前后各留几行，其余相同的折叠起来。
export function diffBlocks(lines: DiffLine[], context = 2): DiffBlock[] {
  const isNearChange = lines.map((_, index) =>
    lines
      .slice(Math.max(0, index - context), index + context + 1)
      .some((line) => line.kind !== "same")
  );
  const blocks: DiffBlock[] = [];
  lines.forEach((line, index) => {
    const last = blocks[blocks.length - 1];
    if (isNearChange[index]) {
      if (last?.kind === "lines") last.lines.push(line);
      else blocks.push({ kind: "lines", lines: [line] });
    } else if (last?.kind === "skipped") {
      last.count += 1;
    } else {
      blocks.push({ kind: "skipped", count: 1 });
    }
  });
  return blocks;
}
