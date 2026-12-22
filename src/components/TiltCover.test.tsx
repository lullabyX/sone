import { describe, it, expect } from "vitest";
import { render } from "@testing-library/react";
import TiltCover, { tiltCanvasPx } from "./TiltCover";

describe("TiltCover", () => {
  it("renders a canvas when enabled (default)", () => {
    const { container } = render(
      <TiltCover>
        <div data-testid="child" />
      </TiltCover>,
    );
    expect(container.querySelector("canvas")).not.toBeNull();
  });
});

describe("tiltCanvasPx", () => {
  it("doubles small covers", () => {
    expect(tiltCanvasPx(500, 1)).toBe(1000);
  });

  it("caps the doubling on a fullscreen 4K cover", () => {
    expect(tiltCanvasPx(1488, 1)).toBe(2232);
  });

  it("never goes below the screen's own resolution", () => {
    expect(tiltCanvasPx(1488, 2)).toBe(2976);
  });
});
