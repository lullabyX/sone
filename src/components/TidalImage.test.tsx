import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import TidalImage from "./TidalImage";

const waiting = new Map<string, () => void>();
let made = 0;

beforeEach(() => {
  waiting.clear();
  URL.createObjectURL = vi.fn(() => `blob:${++made}`);
  vi.mocked(invoke).mockImplementation(
    (_, args) =>
      new Promise((resolve) => {
        const { url } = args as { url: string };
        waiting.set(url, () => resolve(new ArrayBuffer(8)));
      }),
  );
});
afterEach(cleanup);

function setup(src: string) {
  const { container, rerender } = render(<TidalImage src={src} alt="" />);
  return {
    shown: () => container.querySelector("img")?.getAttribute("src"),
    placeholder: () => container.querySelector("svg") !== null,
    show: (next: string) => rerender(<TidalImage src={next} alt="" />),
    arrive: (url: string) => act(async () => waiting.get(url)!()),
  };
}

it("does not bring back an old cover after a song without one", async () => {
  const { shown, placeholder, show, arrive } = setup("a1");
  await arrive("a1");
  const first = shown();
  expect(first).toBeTruthy();

  show("");
  expect(placeholder()).toBe(true);
  show("b1");
  expect(shown()).toBeUndefined();
  await arrive("b1");
  expect(shown()).toBeTruthy();
  expect(shown()).not.toBe(first);
});

it("keeps the old cover until the next one is there", async () => {
  const { shown, show, arrive } = setup("a2");
  await arrive("a2");
  const first = shown();
  show("b2");
  expect(shown()).toBe(first);
  await arrive("b2");
  expect(shown()).toBeTruthy();
  expect(shown()).not.toBe(first);
});
