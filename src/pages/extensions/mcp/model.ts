import type {
  ClientId,
  McpCell,
  McpClientColumn,
  McpEnvInput,
  McpLocation,
  McpMaskedValue,
  McpMatrix,
  McpRow,
  McpServerDraft,
  McpTransport,
} from "@/lib/bindings";

export const USER_SCOPE = { kind: "user" } as const;
const CODEX_NAME = /^[A-Za-z0-9_-]{1,64}$/;
const WEB_ADDRESS = /^https?:\/\/[^\s/]+/i;

/// 能写进去的位置，加上给人看的名字所需的信息。
export interface Place {
  key: string;
  location: McpLocation;
  clientName: string;
  projectPath: string | null;
}

export function locationKey({ client, scope }: McpLocation): string {
  return scope.kind === "project" ? `${client}:${scope.path}` : client;
}

export function placeOf(matrix: McpMatrix, location: McpLocation): Place {
  const column = matrix.clients.find((c) => c.client === location.client);
  return {
    key: locationKey(location),
    location: { client: location.client, scope: location.scope },
    clientName: column?.display_name ?? location.client,
    projectPath: location.scope.kind === "project" ? location.scope.path : null,
  };
}

/// 新建和同步的默认去处：各工具「所有项目」的配置。读不出来的不能写。
export function userPlaces(matrix: McpMatrix): Place[] {
  return matrix.clients
    .filter((column) => !column.read_error)
    .map((column) =>
      placeOf(matrix, { client: column.client, scope: USER_SCOPE })
    );
}

export type ColumnState =
  | { kind: "unknown" }
  | { kind: "none" }
  | { kind: "present"; cell: McpCell; isProjectOnly: boolean; count: number };

/// 一个工具里可能有多份（所有项目一份、某些项目各一份），优先显示所有项目那份。
export function columnState(row: McpRow, column: McpClientColumn): ColumnState {
  if (column.read_error) return { kind: "unknown" };
  const cells = row.cells.filter((cell) => cell.client === column.client);
  if (cells.length === 0) return { kind: "none" };
  const shared = cells.find((cell) => cell.scope.kind === "user");
  return {
    kind: "present",
    cell: shared ?? cells[0],
    isProjectOnly: !shared,
    count: cells.length,
  };
}

/// 后端给的编号从 0 起，给人看用 A、B、C。
export function variantLetter(variant: number): string {
  return String.fromCharCode(65 + (variant % 26));
}

export function variantCount(row: McpRow): number {
  return new Set(row.cells.map((cell) => cell.variant)).size;
}

export function summaryOf(cell: McpCell): string {
  return cell.url ?? [cell.command, ...cell.args].filter(Boolean).join(" ");
}

function pairValue(pairs: McpMaskedValue[], key: string): string | null {
  return pairs.find((pair) => pair.key === key)?.value ?? null;
}

/// `differing_fields` 里的字段名（`url`、`env.TOKEN`…）在这一份里的值。
export function fieldValue(cell: McpCell, field: string): string | null {
  const dot = field.indexOf(".");
  if (dot > 0) {
    const pairs = field.startsWith("env.") ? cell.env : cell.headers;
    return pairValue(pairs, field.slice(dot + 1));
  }
  if (field === "args") return cell.args.join(" ") || null;
  if (field === "transport") return cell.transport;
  if (field === "command") return cell.command || null;
  if (field === "cwd") return cell.cwd;
  return field === "url" ? cell.url : null;
}

export interface PairRow extends McpEnvInput {
  id: number;
}

export interface ServerForm {
  name: string;
  transport: McpTransport;
  command: string;
  args: string;
  cwd: string;
  url: string;
  headers: PairRow[];
  env: PairRow[];
  isEnabled: boolean;
}

const toRows = (pairs: McpMaskedValue[]): PairRow[] =>
  pairs.map(({ key, value }, id) => ({ id, key, value }));

export function emptyForm(): ServerForm {
  return {
    name: "",
    transport: "stdio",
    command: "",
    args: "",
    cwd: "",
    url: "",
    headers: [],
    env: [],
    isEnabled: true,
  };
}

export function formOf(name: string, cell: McpCell): ServerForm {
  return {
    name,
    transport: cell.transport === "unknown" ? "stdio" : cell.transport,
    command: cell.command,
    args: cell.args.join("\n"),
    cwd: cell.cwd ?? "",
    url: cell.url ?? "",
    headers: toRows(cell.headers),
    env: toRows(cell.env),
    isEnabled: cell.is_enabled,
  };
}

const toInputs = (rows: PairRow[]): McpEnvInput[] =>
  rows
    .filter((row) => row.key.trim() || row.value)
    .map(({ key, value }) => ({ key: key.trim(), value }));

export function isRemote(transport: McpTransport): boolean {
  return transport === "http" || transport === "sse";
}

export function draftOf(form: ServerForm): McpServerDraft {
  const remote = isRemote(form.transport);
  return {
    transport: form.transport,
    command: remote ? "" : form.command.trim(),
    args: remote ? [] : form.args.split("\n").filter((line) => line.trim()),
    cwd: form.cwd.trim(),
    url: remote ? form.url.trim() : "",
    headers: remote ? toInputs(form.headers) : [],
    env: toInputs(form.env),
    is_enabled: form.isEnabled,
  };
}

export type FormErrors = Partial<
  Record<"name" | "command" | "url" | "transport" | "targets" | "pairs", string>
>;

export function nameError(name: string, clients: ClientId[]): string | null {
  if (!name.trim()) return "mcp.error.name";
  const isBadForCodex = clients.includes("codex") && !CODEX_NAME.test(name);
  return isBadForCodex ? "mcp.error.name_codex" : null;
}

/// 已经有同名服务器的去处；直接写会盖掉它。
export function takenPlaces(
  matrix: McpMatrix,
  name: string,
  places: Place[]
): Place[] {
  const row = matrix.servers.find((server) => server.name === name.trim());
  const used = new Set(row?.cells.map((cell) => locationKey(cell)));
  return places.filter((place) => used.has(place.key));
}

export function formErrors(form: ServerForm, clients: ClientId[]): FormErrors {
  const errors: FormErrors = {};
  const wrongName = nameError(form.name.trim(), clients);
  if (wrongName) errors.name = wrongName;
  if (isRemote(form.transport)) {
    if (!WEB_ADDRESS.test(form.url.trim())) errors.url = "mcp.error.url";
  } else if (!form.command.trim()) {
    errors.command = "mcp.error.command";
  }
  if (form.transport === "sse" && clients.includes("codex")) {
    errors.transport = "mcp.error.sse_codex";
  }
  const pairs = [...toInputs(form.env), ...toInputs(form.headers)];
  if (pairs.some(({ key }) => !key || key.includes("="))) {
    errors.pairs = "mcp.error.pair_key";
  }
  if (clients.length === 0) errors.targets = "mcp.error.targets";
  return errors;
}
