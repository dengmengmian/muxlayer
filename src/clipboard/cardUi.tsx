import { memo } from "react";
import wechatIcon from "./icons/wechat.png";
import vscodeIcon from "./icons/vscode.png";
import chromeIcon from "./icons/chrome.png";
import notesIcon from "./icons/notes.png";
import previewIcon from "./icons/preview.png";
import terminalIcon from "./icons/terminal.png";
import safariIcon from "./icons/safari.png";
import figmaIcon from "./icons/figma.svg";
import muxLayerIcon from "@/assets/logo.svg";
import openAIIcon from "@/assets/tool-codex-openai.svg";
import { useSourceIcon } from "./sourceIcons";
import {
  AppWindow,
  CodeXml,
  Globe,
  Image as ImageIcon,
  Link2,
  Palette,
  Star,
  Type,
} from "lucide-react";
import type {
  ClipboardGroupView,
  EntryKind,
  HistoryCard,
} from "@/lib/bindings";

export const GROUP_COLORS = [
  ["红色", "#ff453a"],
  ["橙色", "#ff922c"],
  ["黄色", "#f0b400"],
  ["绿色", "#30bd58"],
  ["蓝色", "#0a84ff"],
  ["紫色", "#bf3cda"],
  ["粉色", "#ff2d55"],
  ["灰色", "#8e8e93"],
] as const;

export function groupColorIndex(group: ClipboardGroupView) {
  return group.color ?? ((group.rank ?? 1) - 1) % GROUP_COLORS.length;
}

export function groupDotColor(group: ClipboardGroupView) {
  return GROUP_COLORS[groupColorIndex(group)]![1];
}

export function relativeTime(iso: string): string {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return "";
  const delta = Date.now() - t;
  if (delta < 60_000) return "刚刚";
  if (delta < 3_600_000) return `${Math.floor(delta / 60_000)} 分钟前`;
  if (delta < 86_400_000) return `${Math.floor(delta / 3_600_000)} 小时前`;
  if (delta < 172_800_000) return "昨天";
  return "较早";
}

const KIND_LABEL: Record<EntryKind, string> = {
  plain_text: "文本",
  rich_text: "富文本",
  code: "代码",
  url: "链接",
  hex_color: "颜色",
  image: "图片",
  file_paths: "路径",
};

export function kindLabel(kind: EntryKind): string {
  return KIND_LABEL[kind] ?? "文本";
}

export function cardDetail(card: HistoryCard): string {
  if (card.meta_line.trim()) return card.meta_line.trim();
  const text = card.preview;
  switch (card.kind) {
    case "plain_text":
    case "rich_text":
      return `${[...text].length} 字`;
    case "code":
      return `${Math.max(1, text.split("\n").length)} 行`;
    case "url": {
      try {
        const u = new URL(text.trim());
        return u.hostname;
      } catch {
        return "链接";
      }
    }
    case "hex_color":
      return "HEX";
    case "image":
      return imageDetailLabel(text, card.size_bytes);
    case "file_paths":
      return text.split("\n")[0] ?? "路径";
    default:
      return `${card.size_bytes} B`;
  }
}

function imageDetailLabel(preview: string, sizeBytes: number): string {
  const dim = preview.match(/(\d+)\s*[×x]\s*(\d+)/);
  if (dim) return `${dim[1]} × ${dim[2]}`;
  if (sizeBytes > 0) return `${Math.round(sizeBytes / 1024)} KiB`;
  return "图片";
}

function KindTypeIcon({ kind }: { kind: EntryKind }) {
  const cls = "size-3.5 shrink-0";
  switch (kind) {
    case "code":
      return <CodeXml className={cls} aria-hidden />;
    case "url":
      return <Link2 className={cls} aria-hidden />;
    case "hex_color":
      return <Palette className={cls} aria-hidden />;
    case "image":
      return <ImageIcon className={cls} aria-hidden />;
    case "file_paths":
      return <Globe className={cls} aria-hidden />;
    default:
      return <Type className={cls} aria-hidden />;
  }
}

const apps = new Map([
  ["chatgpt", { icon: openAIIcon, color: "#101e46" }],
  ["muxlayer", { icon: muxLayerIcon, color: "#285cca" }],
  ["code", { icon: vscodeIcon, color: "#11659b" }],
  ["wechat", { icon: wechatIcon, color: "#127456" }],
  ["chrome", { icon: chromeIcon, color: "#ad4833" }],
  ["notes", { icon: notesIcon, color: "#906019" }],
  ["preview", { icon: previewIcon, color: "#38639b" }],
  ["terminal", { icon: terminalIcon, color: "#323846" }],
  ["safari", { icon: safariIcon, color: "#146e86" }],
  ["figma", { icon: figmaIcon, color: "#7049ac" }],
]);

const aliases = new Map([
  ["微信", "wechat"],
  ["weixin", "wechat"],
  ["vs code", "code"],
  ["visual studio code", "code"],
  ["google chrome", "chrome"],
  ["备忘录", "notes"],
  ["预览", "preview"],
  ["终端", "terminal"],
]);

function appKey(name: string | null) {
  const key =
    name
      ?.trim()
      .toLowerCase()
      .replace(/\.(app|exe)$/, "") ?? "";
  return aliases.get(key) ?? key;
}

// Stable across restarts and sorting. All swatches support small white text.
const swatches = [
  "#485c95",
  "#70529c",
  "#23706d",
  "#9e465e",
  "#945032",
  "#485e79",
  "#3b6c4a",
  "#88517d",
];

function headerColor(name: string | null) {
  const key = appKey(name);
  if (!key) return "#546075";
  const app = apps.get(key);
  if (app) return app.color;
  let hash = 0;
  for (let i = 0; i < key.length; i++)
    hash = (hash * 31 + key.charCodeAt(i)) | 0;
  return swatches[Math.abs(hash) % swatches.length];
}

export function AppAvatar({
  name,
  visible = true,
}: {
  name: string | null;
  visible?: boolean;
}) {
  const bundled = apps.get(appKey(name))?.icon;
  const lookup =
    (!bundled || bundled === openAIIcon) && !/\.exe$/i.test(name ?? "");
  const native = useSourceIcon(lookup ? name : null, visible);
  const src = native ?? bundled;
  if (src)
    return (
      <img
        className="clipboard-app-avatar"
        src={src}
        style={
          src === openAIIcon ? { background: "white", padding: 2 } : undefined
        }
        alt=""
        decoding="async"
        draggable={false}
      />
    );
  return (
    <span className="clipboard-app-avatar" aria-hidden>
      <AppWindow className="size-4" />
    </span>
  );
}

export const CardHeader = memo(function CardHeader({
  name,
  showSource,
  visible,
  favorite,
  kind,
  time,
}: {
  name: string | null;
  showSource: boolean;
  visible: boolean;
  favorite: boolean;
  kind: EntryKind;
  time: string;
}) {
  return (
    <header
      className="clipboard-card-header"
      style={{ backgroundColor: headerColor(showSource ? name : null) }}
    >
      {showSource && <AppAvatar name={name} visible={visible} />}
      <span className="clipboard-card-app-name">
        {!showSource ? kindLabel(kind) : (name ?? "未知")}
      </span>
      {favorite ? (
        <Star
          className="clipboard-card-star size-3.5 shrink-0"
          fill="currentColor"
          aria-hidden
        />
      ) : null}
      <span className="clipboard-card-header-grow" />
      <span
        className="clipboard-kind-icon"
        role="img"
        title={kindLabel(kind)}
        aria-label={kindLabel(kind)}
      >
        <KindTypeIcon kind={kind} />
      </span>
      <span className="clipboard-card-time">{time}</span>
    </header>
  );
});

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function highlightCodeHtml(code: string): string {
  return escapeHtml(code)
    .replace(
      /\b(function|const|return|git|import|export|async|await|let|var)\b/g,
      '<em class="kw">$1</em>'
    )
    .replace(/\b(\w+)\s*\(/g, '<b class="fn">$1</b>(');
}

function parseUrl(text: string): URL | null {
  try {
    return new URL(text.trim());
  } catch {
    return null;
  }
}

function normalizeHex(text: string): string | null {
  const m = text.trim().match(/^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/);
  return m ? text.trim() : null;
}

export function CardPreviewBody({ card }: { card: HistoryCard }) {
  const { kind, preview, thumb_ref: thumbRef } = card;

  if (kind === "image") {
    const src = thumbRef?.startsWith("data:image/png;base64,")
      ? thumbRef
      : null;
    if (!src) return <span>缩略图不可用</span>;
    return (
      <img
        className="clipboard-card-art"
        src={src}
        alt={preview || "图片"}
        draggable={false}
      />
    );
  }

  if (kind === "hex_color") {
    const hex = normalizeHex(preview);
    if (!hex) return <div className="clipboard-card-text">{preview}</div>;
    return (
      <div className="clipboard-card-color" style={{ background: hex }}>
        {hex}
      </div>
    );
  }

  if (kind === "url") {
    const url = parseUrl(preview);
    const host = url?.hostname ?? preview;
    const path = url?.pathname && url.pathname !== "/" ? url.pathname : "";
    const isGithub = host === "github.com";
    return (
      <div className="clipboard-card-url">
        <div className="clipboard-card-url-og">
          {isGithub ? (
            <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden>
              <path
                fill="currentColor"
                d="M12 0C5.37 0 0 5.37 0 12c0 5.3 3.44 9.8 8.2 11.39.6.11.82-.26.82-.58v-2.2c-3.34.72-4.04-1.42-4.04-1.42-.55-1.39-1.34-1.76-1.34-1.76-1.09-.74.08-.73.08-.73 1.21.09 1.84 1.24 1.84 1.24 1.07 1.83 2.8 1.3 3.49 1 .11-.78.42-1.3.76-1.6-2.66-.3-5.46-1.34-5.46-5.94 0-1.31.47-2.38 1.24-3.22-.12-.3-.54-1.52.12-3.17 0 0 1.01-.32 3.3 1.23a11.6 11.6 0 0 1 6 0c2.29-1.55 3.3-1.23 3.3-1.23.66 1.65.24 2.87.12 3.17a4.63 4.63 0 0 1 1.24 3.22c0 4.61-2.8 5.63-5.48 5.93.43.37.82 1.11.82 2.24v3.25c0 .32.22.7.83.58A12 12 0 0 0 12 0Z"
              />
            </svg>
          ) : (
            <Link2 className="size-5 shrink-0" aria-hidden />
          )}
          <span className="truncate">{host}</span>
        </div>
        {path ? (
          <b className="clipboard-card-url-path">{path.replace(/^\//, "")}</b>
        ) : null}
      </div>
    );
  }

  if (kind === "code") {
    return (
      <div
        className="clipboard-card-code"
        dangerouslySetInnerHTML={{ __html: highlightCodeHtml(preview) }}
      />
    );
  }

  return <div className="clipboard-card-text">{preview}</div>;
}

export function PreviewContentBody({
  kind,
  text,
  thumbRef,
}: {
  kind: EntryKind;
  text: string;
  thumbRef?: string | null;
}) {
  if (kind === "image") {
    const src = text.startsWith("data:image/png;base64,") ? text : thumbRef;
    if (!src?.startsWith("data:image/png;base64,"))
      return <span>图片不可用</span>;
    return (
      <img
        className="clipboard-preview-art"
        src={src}
        alt=""
        draggable={false}
      />
    );
  }
  if (kind === "hex_color") {
    const hex = normalizeHex(text) ?? text;
    return (
      <div className="clipboard-preview-color" style={{ background: hex }}>
        {hex}
      </div>
    );
  }
  if (kind === "code") {
    return (
      <pre
        className="clipboard-preview-code"
        dangerouslySetInnerHTML={{ __html: highlightCodeHtml(text) }}
      />
    );
  }
  return <pre className="clipboard-preview-text">{text}</pre>;
}
