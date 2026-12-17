import type { PetState } from "@/types/pet";
import { PetArt, PetFace, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function OctopusPet({ state }: Props) {
  return (
    <PetArt state={state}>
      <PetPart
        sheet="bodies"
        viewBox="425 510 395 251"
        x={3}
        y={51}
        width={94}
        height={60}
      />
      <g className="pet-head">
        <PetPart
          sheet="heads"
          viewBox="444 475 359 343"
          x={13}
          y={8}
          width={74}
          height={70}
        />
        <PetFace state={state} y={51} spacing={14} />
      </g>
    </PetArt>
  );
}
