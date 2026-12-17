import type { PetState } from "@/types/pet";
import { PetArt, PetFace, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function CoderPet({ state }: Props) {
  return (
    <PetArt state={state}>
      <PetPart
        sheet="bodies"
        viewBox="854 912 358 261"
        x={18}
        y={63}
        width={64}
        height={49}
      />
      <g className="pet-head">
        <PetPart
          sheet="heads"
          viewBox="833 844 400 361"
          x={8}
          y={2}
          width={84}
          height={75}
        />
        <PetFace state={state} y={55} spacing={15} />
      </g>
    </PetArt>
  );
}
