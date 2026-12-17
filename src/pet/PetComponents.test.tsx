import { describe, it, expect } from "vitest";
import { render } from "@testing-library/react";
import { RobotPet } from "./pets/RobotPet";
import { PixelCat } from "./pets/PixelCat";
import { SlimePet } from "./pets/SlimePet";
import { FoxPet } from "./pets/FoxPet";
import { OctopusPet } from "./pets/OctopusPet";
import { GhostPet } from "./pets/GhostPet";
import { OxPet } from "./pets/OxPet";
import { SuperSoldierPet } from "./pets/SuperSoldierPet";
import { CoderPet } from "./pets/CoderPet";
import type { PetState } from "@/types/pet";

const PET_COMPONENTS = [
  { name: "RobotPet", Component: RobotPet },
  { name: "PixelCat", Component: PixelCat },
  { name: "SlimePet", Component: SlimePet },
  { name: "FoxPet", Component: FoxPet },
  { name: "OctopusPet", Component: OctopusPet },
  { name: "GhostPet", Component: GhostPet },
  { name: "OxPet", Component: OxPet },
  { name: "SuperSoldierPet", Component: SuperSoldierPet },
  { name: "CoderPet", Component: CoderPet },
];

const STATES: PetState[] = ["idle", "active", "error", "sleep", "poke"];

describe("pet SVG components", () => {
  for (const { name, Component } of PET_COMPONENTS) {
    describe(name, () => {
      for (const state of STATES) {
        it(`renders for state ${state}`, () => {
          const { container } = render(<Component state={state} />);
          const svg = container.querySelector("svg")!;
          expect(svg).toBeInTheDocument();
          expect(svg).toHaveAttribute("viewBox", "0 0 100 120");
          expect(svg).toHaveAttribute("data-state", state);
          // 桌宠窗口、设置和会话头像都要能离线加载手办素材。
          const layers = svg.querySelectorAll("image");
          expect(layers.length).toBeGreaterThan(0);
          for (const layer of layers) {
            expect(layer.getAttribute("href")).toMatch(
              /^\/(?!\/)|^data:image\//
            );
          }
          expect(svg.querySelector(".pet-eyes, .pet-shades") !== null).toBe(
            state === "idle" || state === "active"
          );
          expect(svg.querySelector(".pet-alert") !== null).toBe(
            state === "error"
          );
          // SVG 内置动画无法随系统的「减少动态效果」一起关闭。
          expect(svg.querySelector("animate, animateTransform")).toBeNull();
        });
      }
    });
  }
});
