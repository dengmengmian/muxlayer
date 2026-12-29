import { useEffect, useRef, useState } from "react";
import type { ShotRecognition } from "@/lib/bindings";

// Sample the crop before drawing. The median avoids picking up thin glyph strokes.
function drawTranslation(
  canvas: HTMLCanvasElement,
  image: HTMLImageElement,
  shot: ShotRecognition,
  translated: string[]
) {
  canvas.width = image.naturalWidth;
  canvas.height = image.naturalHeight;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) throw new Error("Canvas unavailable");
  ctx.drawImage(image, 0, 0);
  const { width, height } = canvas;
  const pixels = ctx.getImageData(0, 0, width, height).data;
  ctx.textBaseline = "middle";
  shot.lines.forEach(({ rect, text }, i) => {
    if (text === translated[i]) return;
    const [left, top, w, h] = rect;
    const x = Math.floor(left * width);
    const y = Math.floor(top * height);
    const right = Math.min(width, Math.ceil((left + w) * width));
    const bottom = Math.min(height, Math.ceil((top + h) * height));
    const samples: number[] = [];
    for (
      let row = y;
      row < bottom;
      row += Math.max(1, Math.floor((bottom - y) / 8))
    ) {
      for (
        let col = x;
        col < right;
        col += Math.max(1, Math.floor((right - x) / 24))
      ) {
        samples.push((row * width + col) * 4);
      }
    }
    const light = (p: number) =>
      pixels[p] * 0.299 + pixels[p + 1] * 0.587 + pixels[p + 2] * 0.114;
    samples.sort((a, b) => light(a) - light(b));
    const bg = samples[Math.floor(samples.length / 2)];
    ctx.fillStyle =
      "rgb(" + pixels[bg] + "," + pixels[bg + 1] + "," + pixels[bg + 2] + ")";
    ctx.fillRect(x, y, right - x, bottom - y);
    ctx.fillStyle = light(bg) > 145 ? "#171717" : "#fafafa";
    const value = translated[i];
    const size = (bottom - y) * 0.86;
    ctx.font = size + "px system-ui, sans-serif";
    const scale = Math.min(1, (right - x) / ctx.measureText(value).width);
    ctx.font = size * Math.max(0.68, scale) + "px system-ui, sans-serif";
    ctx.fillText(value, x, (y + bottom) / 2, right - x);
  });
}

export function TranslatedImage({
  shot,
  translated,
  alt,
  onError,
}: {
  shot: ShotRecognition;
  translated?: string[];
  alt: string;
  onError: () => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [zoom, setZoom] = useState(false);
  useEffect(() => {
    const image = new Image();
    image.onerror = onError;
    image.onload = () => {
      if (!canvas.current || !translated) return;
      try {
        drawTranslation(canvas.current, image, shot, translated);
      } catch {
        onError();
      }
    };
    if (translated) image.src = "data:image/png;base64," + shot.png;
    return () => {
      image.onload = null;
      image.onerror = null;
    };
  }, [shot, translated, onError]);
  const style = zoom
    ? "m-auto max-w-none cursor-zoom-out"
    : "m-auto max-h-full max-w-full object-contain cursor-zoom-in";
  return translated ? (
    <canvas
      ref={canvas}
      aria-label={alt}
      className={style}
      onClick={() => setZoom(!zoom)}
    />
  ) : (
    <img
      src={"data:image/png;base64," + shot.png}
      alt={alt}
      onError={onError}
      className={style}
      onClick={() => setZoom(!zoom)}
    />
  );
}
