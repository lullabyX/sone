import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import PresetCard from "./PresetCard";
import { CORRECTION, headphones, ownPreset } from "./testState";

afterEach(cleanup);

const names = () => screen.queryAllByRole("button").map((b) => b.textContent);

it("shows only controls that lead somewhere", () => {
  render(<PresetCard preset={headphones()} hasPresets />);
  expect(names()).toEqual([]);
  cleanup();
  const onChange = vi.fn();
  const onVersions = vi.fn();
  render(
    <PresetCard
      preset={headphones()}
      hasPresets
      onChange={onChange}
      onVersions={onVersions}
    />,
  );
  expect(names()).toEqual(["Change", "Other versions"]);
  screen.getAllByRole("button").forEach((b) => fireEvent.click(b));
  expect(onChange).toHaveBeenCalledTimes(1);
  expect(onVersions).toHaveBeenCalledTimes(1);
});

it("asks for a first choice", () => {
  const { container } = render(<PresetCard preset={null} hasPresets={false} />);
  expect(container.textContent).toBe("");
  cleanup();
  render(<PresetCard preset={null} hasPresets={false} onChange={() => {}} />);
  expect(names()[0]).toMatch(/^Choose your headphones/);
  cleanup();
  render(<PresetCard preset={null} hasPresets onChange={() => {}} />);
  expect(names()).toEqual(["Choose a preset"]);
});

it("says what the grey line is, also on an own preset", () => {
  const text = (bands: typeof CORRECTION) => {
    cleanup();
    const { container } = render(
      <PresetCard preset={ownPreset({ bands })} hasPresets />,
    );
    const sample = container.querySelector("[data-sample]");
    return [sample?.nextElementSibling?.textContent, container.textContent];
  };
  const [beside, all] = text(CORRECTION);
  expect(beside).toBe("Headphone correction");
  expect(all).toContain("Your own preset");
  expect(text([])).toEqual([undefined, "Late nightsYour own preset"]);
});

it("leaves out a version that only repeats the credit", () => {
  const version = (label: string) => {
    cleanup();
    const credit = {
      maker: "AutoEq",
      measuredBy: "crinacle",
      link: null,
      viaOpra: false,
    };
    const { container } = render(
      <PresetCard preset={headphones({ version: label, credit })} hasPresets />,
    );
    return container.querySelector("[data-version]")?.textContent;
  };
  expect(version("crinacle")).toBeUndefined();
  expect(version("crinacle • GRAS 43AG-7")).toBe("GRAS 43AG-7");
  expect(version("Harman Target • 2020")).toBe("Harman Target • 2020");
});
