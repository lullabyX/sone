import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { compile } from "tailwindcss";
import type { Taste } from "../../api/equalizer";
import { loadLanguage } from "../../i18n";
import { setFormatLocale } from "../../lib/localeFormat";
import EqCurve from "./EqCurve";
import { CORRECTION } from "./testState";

const FLAT: Taste = [0, 0, 0, 0, 0];
/** Plot height 260 at ±13 dB: 10 px per dB. */
const HEIGHT = 280;

beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["requestAnimationFrame", "cancelAnimationFrame"],
  });
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(360);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(
    new DOMRect(100, 50, 360, HEIGHT),
  );
});
afterEach(async () => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
  document.documentElement.style.zoom = "";
  setFormatLocale("en", []);
  await loadLanguage("en");
});

function setup(start: Taste = FLAT, disabled = false, heightPx = HEIGHT) {
  const onChange = vi.fn<(taste: Taste) => void>();
  const onCommit = vi.fn<(taste: Taste) => void>();
  const onCancel = vi.fn<(taste: Taste) => void>();
  let props = { taste: start, disabled, correction: CORRECTION };
  const ui = () => (
    <EqCurve
      {...props}
      heightPx={heightPx}
      onChange={onChange}
      onCommit={(taste) => {
        onCommit(taste);
        become({ taste });
      }}
      onCancel={(taste) => {
        onCancel(taste);
        become({ taste });
      }}
    />
  );
  const view = render(ui());
  const become = (next: Partial<typeof props>) => {
    props = { ...props, ...next };
    if (!view.container.firstChild) return;
    view.rerender(ui());
  };
  return { ...view, onChange, onCommit, onCancel, become };
}

const dot = (name: string) => screen.getByRole("slider", { name });
const values = () =>
  screen
    .getAllByRole("slider")
    .map((d) => Number(d.getAttribute("aria-valuenow")));
const nextFrame = () => act(() => vi.advanceTimersToNextFrame());
const press = (el: Element, clientY = 100, clientX = 0) =>
  fireEvent.pointerDown(el, { pointerId: 1, buttons: 1, clientX, clientY });
const move = (clientY: number, el: Element | Window = window) =>
  fireEvent.pointerMove(el, { pointerId: 1, buttons: 1, clientY });
const release = (clientY: number, el: Element | Window = window) =>
  fireEvent.pointerUp(el, { pointerId: 1, clientY });

describe("dragging", () => {
  it("changes only that dot, in half dB steps", () => {
    const { onChange, onCommit } = setup([0, 2, 0, 0, 0]);
    press(dot("Voices"));
    move(67);
    nextFrame();
    expect(onChange.mock.calls).toEqual([[[0, 2, 3.5, 0, 0]]]);
    expect(values()).toEqual([0, 2, 3.5, 0, 0]);
    release(67);
    expect(onCommit.mock.calls).toEqual([[[0, 2, 3.5, 0, 0]]]);
  });

  it.each([200, 104])(
    "can move it by a single step on a curve %i px high",
    (heightPx) => {
      setup(FLAT, false, heightPx);
      press(dot("Bass"));
      move(96);
      nextFrame();
      expect(values()[1]).toBe(0.5);
      move(104);
      nextFrame();
      expect(values()[1]).toBe(-0.5);
      release(104);
    },
  );

  it("stops at 10 dB, and comes back with the pointer", () => {
    setup();
    press(dot("Deep"));
    move(-500);
    nextFrame();
    expect(values()[0]).toBe(10);
    move(900);
    nextFrame();
    expect(values()[0]).toBe(-10);
    move(100);
    nextFrame();
    expect(values()[0]).toBe(0);
  });

  it("follows the pointer once per frame", () => {
    const { onChange } = setup();
    press(dot("Air"));
    move(90);
    move(80);
    move(70);
    expect(onChange).not.toHaveBeenCalled();
    nextFrame();
    expect(onChange.mock.calls).toEqual([[[0, 0, 0, 0, 3]]]);
    move(71);
    nextFrame();
    expect(onChange).toHaveBeenCalledTimes(1);
  });

  it("keeps the last position when released, also outside the window", () => {
    const { onChange, onCommit } = setup();
    press(dot("Bass"));
    move(60);
    release(50);
    expect(onCommit.mock.calls).toEqual([[[0, 5, 0, 0, 0]]]);
    move(0);
    nextFrame();
    expect(onChange).not.toHaveBeenCalled();
    expect(values()).toEqual([0, 5, 0, 0, 0]);
  });

  it.each([
    [
      "the pointer is taken away",
      () => fireEvent.pointerCancel(window, { pointerId: 1 }),
    ],
    ["the window loses the focus", () => fireEvent.blur(window)],
    [
      "the release was missed",
      () =>
        fireEvent.pointerMove(window, { pointerId: 1, buttons: 0, clientY: 0 }),
    ],
    [
      "only the right button is still down",
      () =>
        fireEvent.pointerMove(window, { pointerId: 1, buttons: 2, clientY: 0 }),
    ],
  ])("ends when %s", (_, end) => {
    const { onCommit } = setup();
    press(dot("Bass"));
    move(60);
    nextFrame();
    end();
    expect(onCommit).toHaveBeenCalledTimes(1);
    expect(values()).toEqual([0, 4, 0, 0, 0]);
    move(0);
    nextFrame();
    expect(values()).toEqual([0, 4, 0, 0, 0]);
  });

  it("goes back with Escape", () => {
    const { onChange, onCommit, onCancel } = setup([0, 1, 0, 0, 0]);
    press(dot("Bass"));
    move(60);
    nextFrame();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onCancel.mock.calls).toEqual([[[0, 1, 0, 0, 0]]]);
    expect(values()).toEqual([0, 1, 0, 0, 0]);
    move(0);
    nextFrame();
    release(0);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onCommit).not.toHaveBeenCalled();
  });

  it("ignores what comes from the backend meanwhile", () => {
    const { become } = setup();
    press(dot("Bass"));
    move(60);
    nextFrame();
    become({ taste: [0, -5, 0, 0, 0] });
    expect(values()).toEqual([0, 4, 0, 0, 0]);
    release(60);
  });

  it("ends when the equalizer is switched off", () => {
    const { become, onChange, onCommit } = setup();
    press(dot("Bass"));
    move(60);
    nextFrame();
    become({ disabled: true });
    expect(onCommit).toHaveBeenCalledTimes(1);
    move(0);
    nextFrame();
    expect(onChange).toHaveBeenCalledTimes(1);
  });

  it("sends nothing new when it goes away", () => {
    const { unmount, onChange, onCommit } = setup();
    press(dot("Bass"));
    move(60);
    nextFrame();
    move(20);
    unmount();
    vi.advanceTimersToNextFrame();
    move(0);
    release(0);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onCommit.mock.calls).toEqual([[[0, 4, 0, 0, 0]]]);
  });

  it("takes only the main button and one pointer", () => {
    const { onChange } = setup();
    fireEvent.pointerDown(dot("Bass"), { pointerId: 1, button: 2, buttons: 2 });
    move(0);
    nextFrame();
    press(dot("Bass"));
    fireEvent.pointerMove(window, { pointerId: 2, buttons: 1, clientY: 0 });
    nextFrame();
    expect(onChange).not.toHaveBeenCalled();
    release(100);
  });

  it("scales with the interface zoom", () => {
    document.documentElement.style.zoom = "2";
    setup();
    press(dot("Bass"));
    move(40);
    nextFrame();
    expect(values()[1]).toBe(3);
    release(40);
  });
});

describe("near a dot", () => {
  // Plot: 100,50 to 460,310, so the centre line is at 180.
  const box = () => screen.getByRole("group");

  it("takes the nearest one, without moving it", () => {
    const { onChange } = setup();
    // Voices is drawn at 900 Hz: 100 + 360 * ln(45) / ln(1000) = 298.
    press(box(), 200, 315);
    nextFrame();
    expect(onChange).not.toHaveBeenCalled();
    move(190);
    nextFrame();
    expect(values()).toEqual([0, 0, 1, 0, 0]);
    release(190);
  });

  it("takes none from far away", () => {
    const { onChange } = setup();
    press(box(), 260, 298);
    move(100);
    nextFrame();
    expect(onChange).not.toHaveBeenCalled();
  });
});

describe("resetting one dot", () => {
  /** Presses, moves by so many px, and releases. */
  const drag = (el: Element, by = 0) => {
    press(el);
    if (by) move(100 + by);
    release(100 + by);
  };

  it("works with a double click", () => {
    const { onCommit } = setup([4, 3, 0, 0, 0]);
    drag(dot("Deep"));
    drag(dot("Deep"));
    fireEvent.doubleClick(dot("Deep"));
    expect(onCommit.mock.calls).toEqual([[[0, 3, 0, 0, 0]]]);
  });

  // The web view goes by time and place, whether or not the dot moved.
  it.each([
    ["clicked, then dragged", 0, -50, 9],
    ["nudged twice", -5, -5, 5],
    ["nudged, then clicked", -5, 0, 4.5],
  ])("doesn't happen to one that was %s", (_, first, second, gain) => {
    setup([4, 3, 0, 0, 0]);
    drag(dot("Deep"));
    drag(dot("Deep"), first);
    drag(dot("Deep"), second);
    fireEvent.doubleClick(dot("Deep"));
    expect(values()).toEqual([gain, 3, 0, 0, 0]);
  });

  it.each([HEIGHT, 104])(
    "works with an unsteady hand on a curve %i px high",
    (heightPx) => {
      const { onChange, onCommit } = setup([4, 3, 0, 0, 0], false, heightPx);
      drag(dot("Deep"), -3);
      drag(dot("Deep"), 3);
      nextFrame();
      expect(onChange).not.toHaveBeenCalled();
      expect(onCommit).not.toHaveBeenCalled();
      fireEvent.doubleClick(dot("Deep"));
      expect(values()).toEqual([0, 3, 0, 0, 0]);
    },
  );

  it("needs both clicks on the curve", () => {
    const { onCommit } = setup([4, 3, 0, 0, 0]);
    drag(dot("Deep"));
    drag(document.body);
    drag(dot("Deep"));
    fireEvent.doubleClick(dot("Deep"));
    expect(onCommit).not.toHaveBeenCalled();
  });

  it("works with Delete", () => {
    setup([4, 3, 0, 0, 0]);
    fireEvent.keyDown(dot("Bass"), { key: "Delete" });
    expect(values()).toEqual([4, 0, 0, 0, 0]);
  });
});

describe("keyboard", () => {
  it("names the dots and says their value", async () => {
    setup([3.5, -2, 0, 0, 10]);
    expect(
      screen
        .getAllByRole("slider")
        .map((d) => [
          d.getAttribute("aria-label"),
          d.getAttribute("aria-valuetext"),
        ]),
    ).toEqual([
      ["Deep", "+3.5 dB"],
      ["Bass", "-2.0 dB"],
      ["Voices", "0.0 dB"],
      ["Detail", "0.0 dB"],
      ["Air", "+10.0 dB"],
    ]);
    setFormatLocale("de", []);
    await act(() => loadLanguage("de"));
    expect(dot("Tiefbass").getAttribute("aria-valuetext")).toBe("+3,5 dB");
  });

  it("moves by half a dB and keeps the key to itself", () => {
    const { onCommit } = setup([0, 9.5, 0, 0, 0]);
    // False: prevented, so the volume shortcut leaves it alone.
    expect(fireEvent.keyDown(dot("Bass"), { key: "ArrowUp" })).toBe(false);
    fireEvent.keyDown(dot("Bass"), { key: "ArrowUp" });
    expect(values()[1]).toBe(10);
    expect(onCommit).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(dot("Bass"), { key: "ArrowDown" });
    fireEvent.keyDown(dot("Bass"), { key: "ArrowLeft" });
    fireEvent.keyDown(dot("Bass"), { key: "ArrowRight" });
    expect(values()[1]).toBe(9.5);
  });

  it("leaves other keys and shortcuts alone", () => {
    const { onCommit } = setup();
    for (const init of [
      { key: " " },
      { key: "Tab" },
      { key: "ArrowUp", ctrlKey: true },
      { key: "ArrowUp", altKey: true },
    ])
      expect(fireEvent.keyDown(dot("Bass"), init)).toBe(true);
    expect(onCommit).not.toHaveBeenCalled();
  });
});

it("does nothing while disabled", () => {
  const { onChange, onCommit } = setup([2, 0, 0, 0, 0], true);
  const deep = dot("Deep");
  expect(deep.tabIndex).toBe(-1);
  expect(deep.getAttribute("aria-disabled")).toBe("true");
  press(deep);
  move(0);
  nextFrame();
  fireEvent.keyDown(deep, { key: "ArrowUp" });
  fireEvent.keyDown(deep, { key: "Delete" });
  fireEvent.doubleClick(deep);
  expect(onChange).not.toHaveBeenCalled();
  expect(onCommit).not.toHaveBeenCalled();
});

it("draws both lines, and the taste line during a drag", () => {
  const { container } = setup();
  const line = (name: string) =>
    container.querySelector(`[data-line="${name}"]`)!.getAttribute("d");
  const [grey, flat] = [line("correction"), line("taste")];
  expect(grey).toMatch(/^M0,\d/);
  expect(flat).toMatch(/^M0,130L/);
  press(dot("Deep"));
  move(50);
  nextFrame();
  expect(line("taste")).not.toBe(flat);
  expect(line("correction")).toBe(grey);
  release(50);
});

it("marks 6 dB up and down, the same distance from the middle", () => {
  const { container } = setup();
  const all = (query: string) => [
    ...container.querySelectorAll<HTMLElement>(query),
  ];
  const names = all("[data-scale-names] > span");
  expect(names.map((m) => m.textContent)).toEqual(["+6 dB", "-6 dB"]);
  for (const marks of [all("[data-scale] > div"), names]) {
    const [up, down] = marks.map((m) => parseFloat(m.style.top));
    expect(up).toBeCloseTo(70);
    expect(down).toBeCloseTo(190);
  }
});

it("writes the scale over the curves, and the dots over the scale", () => {
  const { container } = setup();
  const names = container.querySelector("[data-scale-names]")!;
  const after = (el: Element) =>
    names.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING;
  expect(after(container.querySelector("svg")!)).toBeFalsy();
  expect(after(dot("Deep"))).toBeTruthy();
});

describe("a dot's value", () => {
  const shown = async (name: string) => {
    const label = dot(name).querySelector("span")!;
    const { build } = await compile("@tailwind utilities;");
    return [label.textContent, build(label.className.split(" "))] as const;
  };

  it("shows while the dot is pointed at or has the keyboard", async () => {
    setup([0, 3.5, 0, 0, 0]);
    const [text, css] = await shown("Bass");
    expect(text).toBe("+3.5 dB");
    expect(css).toMatch(/opacity: 0/);
    expect(css).toMatch(/:hover[^{]*\{[^}]*opacity: 100%/);
    expect(css).toMatch(/:focus-visible[^{]*\{[^}]*opacity: 100%/);
    expect(css).not.toMatch(/:focus\)/);
  });

  it("stays during a drag, wherever the pointer is", async () => {
    setup();
    const [, css] = await shown("Bass");
    expect(css).toMatch(/\[data-held\][^{]*\{[^}]*opacity: 100%/);
    press(dot("Bass"));
    expect(dot("Bass").hasAttribute("data-held")).toBe(true);
    expect(dot("Deep").hasAttribute("data-held")).toBe(false);
    move(40);
    nextFrame();
    release(40);
    expect(dot("Bass").hasAttribute("data-held")).toBe(false);
  });
});

it("says on a moved dot how it gets back", () => {
  const { become } = setup([0, 3.5, 0, 0, 0]);
  expect(dot("Bass").title).toBe("+3.5 dB · Double-click to reset");
  expect(dot("Deep").title).toBe("");
  become({ disabled: true });
  expect(dot("Bass").title).toBe("");
});

it("draws the correction again only when it changed", () => {
  const { container, become } = setup();
  const grey = container.querySelector('[data-line="correction"]')!;
  const before = grey.getAttribute("d");
  const draws = vi.spyOn(grey, "setAttribute");
  become({ correction: structuredClone(CORRECTION) });
  expect(draws).not.toHaveBeenCalled();
  become({ correction: CORRECTION.slice(1) });
  expect(grey.getAttribute("d")).not.toBe(before);
});

it("has a ring around the dot that the keyboard is on", async () => {
  setup();
  const { build } = await compile("@tailwind utilities;");
  const css = build(dot("Bass").className.split(" "));
  const focused = css.match(/&:focus-visible \{[^}]*\}/g)?.join();
  expect(focused).toContain("outline-width: 2px");
  // "outline-none" sets this to "none", also for the width above.
  expect(focused).toContain("--tw-outline-style: solid");
});

it("has no ring around a dot that the mouse took", () => {
  const { container } = setup();
  const focus = vi.spyOn(HTMLElement.prototype, "focus");
  press(container.firstElementChild!, 190, 150);
  expect(focus.mock.lastCall).toEqual([
    { preventScroll: true, focusVisible: false },
  ]);
});
