import { useId } from "react";
import type { PetState } from "@/types/pet";
import { PetArt, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function FoxPet({ state }: Props) {
  const lenses = useId();
  return (
    <PetArt state={state}>
      <g className="pet-tail">
        <PetPart
          sheet="bodies"
          viewBox="894 468 305 305"
          x={53}
          y={57}
          width={46}
          height={46}
        />
      </g>
      <PetPart
        sheet="bodies"
        viewBox="48 497 336 269"
        x={19}
        y={62}
        width={60}
        height={49}
      />
      <g className="pet-head">
        <PetPart
          sheet="heads"
          viewBox="26 452 399 360"
          x={3}
          y={3}
          width={91}
          height={69}
        />
        {state === "sleep" ? (
          <path d="M23 45q7 6 14 0m24 0q7 6 14 0" />
        ) : (
          <g
            className={
              state === "idle" || state === "active"
                ? "pet-shades"
                : "pet-shades-tilted"
            }
          >
            <defs>
              <linearGradient id={lenses} x2="0" y2="1">
                <stop stopColor="#454655" />
                <stop offset=".85" stopColor="#0d0b12" />
              </linearGradient>
            </defs>
            <path
              d="M11 38Q26 36 45 39C45 58 16 60 11 38ZM87 38Q72 36 53 39C53 58 82 60 87 38Z"
              fill={`url(#${lenses})`}
              stroke="#15131c"
            />
            <path d="M44 41q5-3 10 0" />
            <path
              d="M21 47l7-7m1 8 7-7m27 6 7-7"
              stroke="white"
              opacity=".32"
              strokeWidth="3.4"
            />
          </g>
        )}
        <path
          d={state === "error" ? "M43 64q6-6 12 0" : "M43 61q6 7 12 0"}
          strokeWidth="2.2"
        />
      </g>
    </PetArt>
  );
}
