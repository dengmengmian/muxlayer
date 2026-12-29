import { useCallback, useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Copy, Check, Languages, LoaderCircle } from "lucide-react";
import { commands, type ShotRecognition } from "@/lib/bindings";
import { I18nProvider, useI18n } from "@/lib/i18n";
import { TranslatedImage } from "./TranslatedImage";

const languages = [
  ["zh", "简体中文", "Chinese (Simplified)"],
  ["en", "英语", "English"],
  ["ja", "日语", "Japanese"],
  ["ko", "韩语", "Korean"],
  ["fr", "法语", "French"],
  ["de", "德语", "German"],
  ["es", "西班牙语", "Spanish"],
  ["ru", "俄语", "Russian"],
  ["it", "意大利语", "Italian"],
  ["pt", "葡萄牙语", "Portuguese"],
];
function defaultTarget(shot: ShotRecognition) {
  const text = shot.lines.map((line) => line.text).join(" ");
  const han = text.match(/\p{Script=Han}/gu)?.length ?? 0;
  const english = text.match(/[a-z]+/gi)?.length ?? 0;
  return han > 0 && han >= english && !/[\u3040-\u30ff]/u.test(text)
    ? "en"
    : "zh";
}

export default function TextWindow({ translate }: { translate: boolean }) {
  return (
    <I18nProvider>
      <ResultPanel translate={translate} />
    </I18nProvider>
  );
}

function ResultPanel({ translate }: { translate: boolean }) {
  const zh = useI18n().locale === "zh";
  const [shot, setShot] = useState<ShotRecognition>();
  const [target, setTarget] = useState("");
  const [translated, setTranslated] = useState<string[]>();
  const [requested, setRequested] = useState(translate);
  const [mode, setMode] = useState<"original" | "image" | "text">(
    translate ? "image" : "text"
  );
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const [copied, setCopied] = useState(false);
  const [notice, setNotice] = useState("");
  const imageFailed = useCallback(() => {
    setMode("text");
    setNotice(
      zh ? "图片显示失败，已切换到文字" : "Image unavailable. Showing text."
    );
  }, [zh]);

  useEffect(() => {
    const close = (event: KeyboardEvent) => {
      if (event.key === "Escape") void getCurrentWindow().close();
    };
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, []);

  useEffect(() => {
    if (shot) return;
    let active = true;
    // Defer until React commits the window, so StrictMode cannot submit two crops.
    const timer = window.setTimeout(async () => {
      try {
        const result = await commands.screenshotRecognize();
        if (!active) return;
        if (result.status === "error") {
          setError(result.error.code);
          return;
        }
        setTarget((current) => current || defaultTarget(result.data));
        setShot(result.data);
      } catch {
        if (active) setError("shot_read");
      }
    }, 0);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [shot, retry]);

  useEffect(() => {
    if (!shot || !requested || !target) return;
    let active = true;
    const timer = window.setTimeout(async () => {
      try {
        const result = await commands.screenshotTranslate(
          shot.lines.map((line) => line.text),
          target
        );
        if (!active) return;
        if (result.status === "error") {
          setError(result.error.code);
          return;
        }
        setTranslated(result.data);
      } catch {
        if (active) setError("shot_gateway");
      }
    }, 100);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [shot, requested, target, retry]);

  function start(language: string) {
    setError("");
    setNotice("");
    setTranslated(undefined);
    setRequested(true);
    setMode("image");
    setTarget(language);
  }

  const busy = !error && (!shot || (requested && !translated));
  const source = shot?.lines.map((line) => line.text).join("\n") ?? "";
  const useTranslation = translated && mode !== "original";
  const content = useTranslation ? translated.join("\n") : source;
  async function copy() {
    try {
      await writeText(content);
      setNotice("");
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    } catch {
      setNotice(zh ? "无法写入剪贴板" : "Clipboard unavailable");
    }
  }
  const copyLabel = useTranslation
    ? zh
      ? "复制译文"
      : "Copy translation"
    : zh
      ? "复制原文"
      : "Copy text";
  let status = "";
  if (shot)
    status = shot.remote
      ? zh
        ? "AI 识别"
        : "AI OCR"
      : zh
        ? "本地识别"
        : "Local OCR";
  if (busy)
    status = shot
      ? zh
        ? "翻译中…"
        : "Translating…"
      : zh
        ? "识别文字中…"
        : "Recognizing text…";
  const tabs = [
    ["original", zh ? "原图" : "Original"],
    ["image", zh ? "译图" : "Translated"],
    ["text", zh ? "文字" : "Text"],
  ] as const;
  const errors: Record<string, string> = {
    shot_blank: zh ? "选区内未识别到文字" : "No text found in this selection.",
    GATEWAY_NOT_RUNNING: zh
      ? "请先启动 MuxLayer 网关，再重试。"
      : "Start the MuxLayer gateway and retry.",
    shot_invalid: zh
      ? "模型返回的内容与选区不匹配，请重试。"
      : "The model response did not match the selection.",
    VALIDATION_ERROR: zh
      ? "选区文字过多，请缩小范围。"
      : "Too much text. Select a smaller area.",
  };
  const failure =
    errors[error] ||
    (shot
      ? zh
        ? "翻译失败，请检查网关和供应商。"
        : "Translation failed. Check your gateway and provider."
      : zh
        ? "识别失败，请检查视觉模型和网关。"
        : "OCR failed. Check the vision model and gateway.");
  return (
    <main className="flex h-screen flex-col bg-bg text-sm text-text-primary">
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-3">
        <div className="flex rounded-md bg-card-secondary p-0.5">
          {tabs.map(([key, label]) => (
            <button
              key={key}
              disabled={key === "image" && !requested}
              aria-pressed={mode === key}
              onClick={() => setMode(key)}
              className="rounded px-3 py-1 text-text-secondary aria-pressed:bg-card aria-pressed:text-text-primary aria-pressed:shadow-sm disabled:opacity-40"
            >
              {label}
            </button>
          ))}
        </div>
        <div className="flex items-center gap-2">
          <Languages size={16} className="text-text-muted" />
          <select
            className="rounded-md border border-border-strong bg-card px-2 py-1.5"
            aria-label={zh ? "目标语言" : "Target language"}
            value={target}
            onChange={(e) =>
              requested && shot
                ? start(e.target.value)
                : setTarget(e.target.value)
            }
          >
            {!target && (
              <option value="" disabled>
                {zh ? "自动判断" : "Auto"}
              </option>
            )}
            {languages.map(([code, cn, en]) => (
              <option key={code} value={code}>
                {zh ? cn : en}
              </option>
            ))}
          </select>
          {!requested && (
            <button
              className="rounded-md bg-accent px-3 py-1.5 text-on-accent disabled:opacity-40"
              disabled={!shot}
              onClick={() => start(target)}
            >
              {zh ? "翻译" : "Translate"}
            </button>
          )}
        </div>
      </header>
      <section className="flex min-h-0 flex-1 overflow-auto bg-card-secondary p-4">
        {shot &&
          (mode === "text" ? (
            <textarea
              className="min-h-full w-full resize-none rounded-md border border-border bg-bg p-4 text-base leading-relaxed outline-none"
              aria-label={zh ? "识别结果" : "Text result"}
              readOnly
              value={content}
            />
          ) : (
            <TranslatedImage
              shot={shot}
              translated={mode === "image" ? translated : undefined}
              alt={zh ? "截图选区" : "Selection"}
              onError={imageFailed}
            />
          ))}
      </section>
      {error && (
        <div
          role="alert"
          className="flex items-center justify-between gap-3 px-4 py-2 text-error"
        >
          {failure}
          {error !== "shot_blank" && (
            <button
              className="shrink-0 underline"
              onClick={() => {
                setError("");
                setRetry((v) => v + 1);
              }}
            >
              {zh ? "重试" : "Retry"}
            </button>
          )}
        </div>
      )}
      <footer className="flex items-center justify-between gap-2 border-t border-border px-4 py-3">
        <span
          role="status"
          className="flex items-center gap-2 text-text-secondary"
        >
          {busy && <LoaderCircle className="animate-spin" size={15} />}
          {notice || status}
        </span>
        <button
          onClick={copy}
          disabled={!content}
          className="flex shrink-0 items-center gap-1.5 rounded-md bg-accent px-3 py-1.5 text-on-accent disabled:opacity-40"
        >
          {copied ? <Check size={15} /> : <Copy size={15} />}
          {copied ? (zh ? "已复制" : "Copied") : copyLabel}
        </button>
      </footer>
    </main>
  );
}
