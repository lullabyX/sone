import { afterEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";

const openUrl = vi.hoisted(() => vi.fn(() => Promise.resolve()));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(() => Promise.resolve("1.2.3")),
}));

import { AVAILABLE_LANGUAGES, loadLanguage } from "../i18n";
import AboutModal from "./AboutModal";

afterEach(async () => {
  cleanup();
  openUrl.mockClear();
  await loadLanguage("en");
});

const open = () =>
  act(async () => void render(<AboutModal open onClose={() => {}} />));

const SOURCES = [
  ["AutoEq", "https://github.com/jaakkopasanen/AutoEq"],
  ["oratory1990", "https://www.reddit.com/r/oratory1990/"],
  ["OPRA", "https://github.com/opra-project/OPRA"],
  ["CC BY-SA 4.0", "https://creativecommons.org/licenses/by-sa/4.0/"],
];

describe("the sources of the headphone presets", () => {
  it.each(AVAILABLE_LANGUAGES)("are credited with links in %s", async (lng) => {
    await loadLanguage(lng);
    await open();
    for (const [name, url] of SOURCES) {
      openUrl.mockClear();
      fireEvent.click(screen.getByRole("button", { name }));
      expect(openUrl.mock.calls).toEqual([[url]]);
    }
  });

  it("are told apart", async () => {
    await open();
    expect(screen.getByText("AutoEq").closest("p")!.textContent).toBe(
      "Headphone presets by AutoEq, and by oratory1990 via OPRA (CC BY-SA 4.0)",
    );
  });
});

it("can be used with the keyboard right away", async () => {
  await open();
  // Everything but the close button scrolls, and starts with the focus.
  expect(document.activeElement!.contains(screen.getByText("AutoEq"))).toBe(
    true,
  );
});
