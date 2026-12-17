import type { PetState } from "@/types/pet";
import { PetArt, PetFace, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function GhostPet({ state }: Props) {
  return (
    <PetArt state={state}>
      <g className="pet-float">
        <PetPart
          sheet="heads"
          viewBox="829 433 394 390"
          x={5}
          y={10}
          width={90}
          height={91}
        />
        <PetFace state={state} y={57} spacing={14} />
      </g>
    </PetArt>
  );
}
