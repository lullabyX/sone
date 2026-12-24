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

import type { Preset } from "../../api/equalizer";
import { loadLanguage } from "../../i18n";
import PresetCredit from "./PresetCredit";
import { headphones, ownPreset } from "./testState";

afterEach(async () => {
  cleanup();
  openUrl.mockClear();
  await loadLanguage("en");
});

const AUTOEQ = {
  maker: "AutoEq",
  measuredBy: "crinacle",
  link: "https://example.org/autoeq",
  viaOpra: false,
};
const shown = (preset: Preset) =>
  render(<PresetCredit preset={preset} />).container.textContent;

it("credits oratory1990 with a link, and OPRA beside it", () => {
  expect(shown(headphones())).toBe("Preset by oratory1990 via OPRA");
  fireEvent.click(screen.getByRole("link", { name: "oratory1990" }));
  expect(openUrl).toHaveBeenCalledWith("https://example.org/hd650.pdf");
});

it("says who measured it", () => {
  expect(shown(headphones({ credit: AUTOEQ }))).toBe(
    "Preset by AutoEq, measured by crinacle",
  );
  expect(screen.getAllByRole("link")).toHaveLength(1);
});

it("has no link without an address", () => {
  shown(headphones({ credit: { ...AUTOEQ, link: null } }));
  expect(screen.queryByRole("link")).toBeNull();
});

it("says when it was edited, and keeps the credit", () => {
  expect(shown(headphones({ bands: [] }))).toBe(
    "Preset by oratory1990 via OPRAEdited by you",
  );
  expect(screen.getByText("Edited by you")).toBeTruthy();
});

describe("an own preset", () => {
  const { credit } = headphones();
  it.each<[string, Partial<Preset>, string]>([
    ["from nothing", {}, ""],
    [
      "built on another",
      { basedOn: "HD 650", credit },
      "Based on HD 650 by oratory1990 via OPRA",
    ],
    [
      "built on AutoEq's",
      { basedOn: "HD 800", credit: AUTOEQ },
      "Based on HD 800 by AutoEq, measured by crinacle",
    ],
    ["built on one without credit", { basedOn: "HD 650" }, "Based on HD 650"],
  ])("%s", (_, over, text) => {
    expect(shown(ownPreset(over))).toBe(text);
  });
});

it("shows names from outside as plain text", async () => {
  const name = "<img src=x> <maker>$t(common:play) {{person}} &amp;";
  const credit = { ...AUTOEQ, maker: name, measuredBy: name };
  const { container } = render(
    <PresetCredit preset={ownPreset({ basedOn: name, credit })} />,
  );
  expect(container.textContent).toBe(
    `Based on ${name} by ${name}, measured by ${name}`,
  );
  expect(container.querySelector("img")).toBeNull();
  await act(() => loadLanguage("pl"));
  expect(container.textContent).toBe(
    `Na podstawie: ${name}, autor: ${name}, pomiary: ${name}`,
  );
});
