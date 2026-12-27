import { describe, it, expect, vi, afterEach } from "vitest";
import { render, cleanup } from "@testing-library/react";

const unregister = vi.fn();
const register = vi.fn((_el: HTMLElement) => unregister);
vi.mock("../lib/playingBarsSurface", () => ({
  registerPlayingBars: (el: HTMLElement) => register(el),
}));
import PlayingBars from "./PlayingBars";

afterEach(() => {
  cleanup();
  register.mockClear();
  unregister.mockClear();
});

describe("PlayingBars", () => {
  it("draws three bars that bounce out of step", () => {
    const { container } = render(<PlayingBars />);
    const delays = Array.from(
      container.querySelectorAll<HTMLElement>(".playing-bar"),
    ).map((bar) => bar.style.animationDelay);
    expect(delays).toEqual(["", "0.2s", "0.4s"]);
  });

  it("offers its bars to the surface while mounted", () => {
    const { container, unmount } = render(<PlayingBars />);
    expect(register).toHaveBeenCalledTimes(1);
    expect(register.mock.calls[0][0]).toBe(container.firstElementChild);
    expect(unregister).not.toHaveBeenCalled();

    unmount();
    expect(unregister).toHaveBeenCalledTimes(1);
  });
});
