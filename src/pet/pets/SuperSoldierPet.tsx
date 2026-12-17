import type { PetState } from "@/types/pet";
import { PetArt, PetFace, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function SuperSoldierPet({ state }: Props) {
  return (
    <PetArt state={state}>
      <g className="pet-cape">
        <PetPart
          sheet="bodies"
          viewBox="826 121 419 217"
          x={8}
          y={60}
          width={93}
          height={44}
        />
      </g>
      <PetPart
        sheet="bodies"
        viewBox="438 902 372 276"
        x={20}
        y={65}
        width={57}
        height={46}
      />
      <g className="pet-head">
        <PetPart
          sheet="heads"
          viewBox="424 856 407 345"
          x={6}
          y={7}
          width={84}
          height={68}
        />
        <g transform="translate(-2 0)">
          <PetFace state={state} y={53} spacing={13} lit hideMouth />
        </g>
      </g>
    </PetArt>
  );
}
