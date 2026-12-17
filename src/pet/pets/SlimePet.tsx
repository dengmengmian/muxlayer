import type { PetState } from "@/types/pet";
import { PetArt, PetFace, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function SlimePet({ state }: Props) {
  return (
    <PetArt state={state}>
      <g className="pet-gel">
        <PetPart
          sheet="heads"
          viewBox="836 92 383 326"
          x={3}
          y={19}
          width={94}
          height={90}
        />
        <PetFace state={state} y={72} spacing={17} />
        {state === "active" && (
          <g stroke="white" strokeWidth="1.2" opacity=".7">
            <circle cx="69" cy="90" r="3.3" />
            <circle cx="76" cy="85" r="1.6" />
          </g>
        )}
      </g>
    </PetArt>
  );
}
