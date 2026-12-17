import { useId, type ReactNode } from "react";
import type { PetState } from "@/types/pet";
import bodies from "./bodies.webp";
import heads from "./heads.webp";
import "./art.css";

interface PetPartProps {
  sheet: "heads" | "bodies";
  viewBox: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

// viewBox 取图集里的像素区域，位置和大小用桌宠的 100 × 120 坐标。
export function PetPart({ sheet, ...frame }: PetPartProps) {
  return (
    <svg {...frame} overflow="hidden" preserveAspectRatio="none">
      <image
        href={sheet === "heads" ? heads : bodies}
        width="1254"
        height="1254"
      />
    </svg>
  );
}

interface PetArtProps {
  state: PetState;
  children: ReactNode;
}

export function PetArt({ state, children }: PetArtProps) {
  const shadow = useId();
  return (
    <svg
      className="pet-art"
      data-state={state}
      width="100"
      height="120"
      viewBox="0 0 100 120"
      fill="none"
      aria-hidden="true"
    >
      <defs>
        <radialGradient id={shadow}>
          <stop stopColor="#101626" stopOpacity=".32" />
          <stop offset="1" stopColor="#101626" stopOpacity="0" />
        </radialGradient>
      </defs>
      <ellipse cx="50" cy="109" rx="41" ry="6.5" fill={`url(#${shadow})`} />
      <g
        className="pet-figure"
        stroke="var(--pet-ink)"
        strokeWidth="2.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        {children}
      </g>
      {state === "error" && (
        <g className="pet-alert" stroke="white">
          <circle cx="86" cy="17" r="10" fill="#d94429" strokeWidth="1.7" />
          <path d="M86 12v5m0 4v.2" strokeWidth="2.7" strokeLinecap="round" />
        </g>
      )}
    </svg>
  );
}

interface PetFaceProps {
  state: PetState;
  y: number;
  spacing: number;
  lit?: boolean;
  hideMouth?: boolean;
}

export function PetFace({ state, y, spacing, lit, hideMouth }: PetFaceProps) {
  const ink = lit ? "var(--pet-led)" : "var(--pet-ink)";
  const sleeping = state === "sleep";
  const wincing = state === "error" || state === "poke";
  return (
    <g
      transform={`translate(50 ${y})`}
      stroke={ink}
      className={lit ? "pet-display" : undefined}
    >
      <g className={sleeping || wincing ? undefined : "pet-eyes"}>
        {[-spacing, spacing].map((x) => {
          if (sleeping)
            return (
              <path key={x} d={`M${x - 5} 1q5 5 10 0`} strokeWidth="2.9" />
            );
          if (wincing)
            return (
              <path
                key={x}
                transform={`translate(${x} 0) scale(${Math.sign(x)} 1)`}
                d="M3 -4l-6 4 6 4"
                strokeWidth="3"
              />
            );
          return (
            <g key={x} transform={`translate(${x} 0)`} fill={ink} stroke="none">
              {lit ? (
                <>
                  <rect x="-3.3" y="-6.1" width="6.6" height="12.2" rx="3.3" />
                  <circle cx="-0.8" cy="-3.5" r="1.2" fill="white" />
                </>
              ) : (
                <>
                  <ellipse rx="4.1" ry="5.8" />
                  <ellipse cy="-1.7" rx="3.4" ry="3.6" fill="#423b43" />
                  <circle cx="-1.2" cy="-2.6" r="1.55" fill="white" />
                </>
              )}
            </g>
          );
        })}
      </g>
      {!hideMouth &&
        (state === "active" ? (
          <ellipse cy="7" rx="3" ry="3.4" fill={ink} stroke="none" />
        ) : (
          <path
            d={state === "error" ? "M-4 9Q0 3 4 9" : "M-4 6Q0 11 4 6"}
            strokeWidth="2.3"
          />
        ))}
    </g>
  );
}
