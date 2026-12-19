import { CornerDownLeft, Star, X } from "lucide-react";
import type { HistoryCard, HistoryPreview } from "@/lib/bindings";
import {
  AppAvatar,
  PreviewContentBody,
  cardDetail,
  kindLabel,
  relativeTime,
} from "./cardUi";

export type PreviewOverlayProps = {
  card: HistoryCard;
  showSource: boolean;
  preview: HistoryPreview;
  onClose: () => void;
  onPaste: () => void;
  onToggleFavorite: () => void;
};

export function PreviewOverlay({
  card,
  showSource,
  preview,
  onClose,
  onPaste,
  onToggleFavorite,
}: PreviewOverlayProps) {
  const detail = cardDetail(card);
  const time = relativeTime(card.copied_at);
  const type = kindLabel(card.kind);

  return (
    <div
      className="clipboard-preview-overlay"
      role="dialog"
      aria-label="内容预览"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="clipboard-preview-dialog">
        <div className="clipboard-preview-head">
          <h2 className="clipboard-preview-title">内容预览</h2>
          <button
            type="button"
            className="clipboard-preview-close"
            aria-label="关闭"
            onClick={onClose}
          >
            <X className="size-4" />
          </button>
        </div>
        <div className="clipboard-preview-divider" />
        <div className="clipboard-preview-meta">
          {showSource && (
            <>
              <AppAvatar name={card.source_app} />
              <span className="clipboard-preview-meta-app">
                {card.source_app ?? "未知"}
              </span>
            </>
          )}
          <span className="clipboard-preview-meta-muted">
            {time} · {type} · {detail}
          </span>
        </div>
        <div className="clipboard-preview-content">
          <PreviewContentBody
            kind={preview.kind}
            text={preview.text}
            thumbRef={card.thumb_ref}
          />
        </div>
        <div className="clipboard-preview-foot">
          <button
            type="button"
            className="clipboard-preview-fav"
            onClick={() => void onToggleFavorite()}
          >
            <Star
              className="size-4"
              fill={card.favorite ? "currentColor" : "none"}
              aria-hidden
            />
            {card.favorite ? "取消收藏" : "收藏"}
          </button>
          <button
            type="button"
            className="clipboard-preview-paste"
            onClick={() => void onPaste()}
          >
            粘贴
            <CornerDownLeft className="size-4" aria-hidden />
          </button>
        </div>
      </div>
    </div>
  );
}
