import type { PetState } from "@/types/pet";
import { PetArt, PetFace, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function OxPet({ state }: Props) {
  return (
    <PetArt state={state}>
      <PetPart
        sheet="bodies"
        viewBox="42 912 348 265"
        x={20}
        y={63}
        width={60}
        height={48}
      />
      <g className="pet-head">
        <PetPart
          sheet="heads"
          viewBox="13 844 404 364"
          x={5}
          y={5}
          width={90}
          height={78}
        />
        <PetFace state={state} y={48} spacing={15} hideMouth />
        <path d={state === "error" ? "M44 73q6-7 12 0" : "M44 71q6 7 12 0"} />
      </g>
    </PetArt>
  );
}
