import type { PetState } from "@/types/pet";
import { PetArt, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function PixelCat({ state }: Props) {
  return (
    <PetArt state={state}>
      <g className="pet-tail">
        <PetPart
          sheet="bodies"
          viewBox="715 94 93 197"
          x={73}
          y={59}
          width={20}
          height={41}
        />
      </g>
      <PetPart
        sheet="bodies"
        viewBox="454 131 261 220"
        x={18}
        y={64}
        width={57}
        height={47}
      />
      <g className="pet-head">
        <PetPart
          sheet="heads"
          viewBox="439 85 370 317"
          x={7}
          y={7}
          width={79}
          height={67}
        />
        <g stroke="none">
          {state === "sleep" ? (
            <path d="M24 51h10M58 51h10" stroke="#182137" strokeWidth="4" />
          ) : state === "error" || state === "poke" ? (
            <path
              d="M24 44l9 6-9 6M68 44l-9 6 9 6"
              fill="none"
              stroke="#182137"
              strokeWidth="3"
            />
          ) : (
            <g className="pet-eyes">
              <path fill="#182137" d="M26 44h8v12h-8ZM58 44h8v12h-8Z" />
              <path fill="white" d="M26 44h4v4h-4ZM58 44h4v4h-4Z" />
            </g>
          )}
          <path d="M38 58h6v-3h4v3h6v3h-6v-2h-4v2h-6Z" fill="#182137" />
        </g>
      </g>
    </PetArt>
  );
}
