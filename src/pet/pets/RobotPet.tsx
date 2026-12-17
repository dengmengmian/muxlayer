import { useId } from "react";
import type { PetState } from "@/types/pet";
import { PetArt, PetFace, PetPart } from "./PetArt";

interface Props {
  state: PetState;
}

export function RobotPet({ state }: Props) {
  const arm = useId();
  const torso = useId();
  const body = (
    <PetPart
      sheet="bodies"
      viewBox="39 115 362 243"
      x={17}
      y={66}
      width={66}
      height={46}
    />
  );
  return (
    <PetArt state={state}>
      <defs>
        <clipPath id={arm}>
          <path d="M65 68H84V96H71L69 90L65 78Z" />
        </clipPath>
        <clipPath id={torso}>
          <path d="M14 62H66V78L70 90L71 96H86V113H14Z" />
        </clipPath>
      </defs>
      <g clipPath={`url(#${torso})`}>{body}</g>
      <g className="pet-wave">
        <g clipPath={`url(#${arm})`}>{body}</g>
      </g>
      <g className="pet-head">
        <g className="pet-aerial">
          <PetPart
            sheet="heads"
            viewBox="171 29 110 111"
            x={39}
            y={3}
            width={22}
            height={23}
          />
        </g>
        <PetPart
          sheet="heads"
          viewBox="28 137 402 272"
          x={9}
          y={25}
          width={82}
          height={55}
        />
        <PetFace state={state} y={55} spacing={13} lit />
      </g>
    </PetArt>
  );
}
