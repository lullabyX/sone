import { expect, it, vi } from "vitest";
import { act, fireEvent, screen } from "@testing-library/react";
import { TvSettingsRow } from "./TvSettingsParts";
import { renderTv, setupTvTest } from "./tvTestUtils";

setupTvTest();

it("an actionable row is a focusable button that calls onSelect with no arguments", () => {
  const onSelect = vi.fn();
  renderTv(
    <TvSettingsRow title="Autoplay" subtitle="s" toggle onSelect={onSelect} />,
  );
  const b = screen.getByRole("button", { name: /autoplay/i });
  expect(b.hasAttribute("data-tv-focusable")).toBe(true);
  expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe("true");
  fireEvent.click(b);
  expect(onSelect.mock.calls).toEqual([[]]);
});

it("a row disabled under the focus keeps it, without effect, until it leaves", () => {
  const onSelect = vi.fn();
  const rows = (disabled: boolean) => (
    <>
      <TvSettingsRow title="Autoplay" disabled={disabled} onSelect={onSelect} />
      <TvSettingsRow title="Other" onSelect={() => {}} />
    </>
  );
  const { rerender } = renderTv(rows(false));
  const row = screen.getByRole<HTMLButtonElement>("button", {
    name: "Autoplay",
  });
  act(() => row.focus());
  rerender(rows(true));
  expect(document.activeElement).toBe(row);
  expect([row.disabled, row.ariaDisabled]).toEqual([false, "true"]);
  fireEvent.click(row);
  expect(onSelect).not.toHaveBeenCalled();
  // The window losing the focus isn't leaving it.
  fireEvent.blur(row);
  expect(row.disabled).toBe(false);
  act(() => screen.getByRole("button", { name: "Other" }).focus());
  expect(row.disabled).toBe(true);
  rerender(rows(false));
  expect([row.disabled, row.ariaDisabled]).toEqual([false, null]);
});

it("an information row is not focusable", () => {
  renderTv(<TvSettingsRow title="Version" value="1.0" />);
  expect(screen.queryByRole("button")).toBeNull();
});
