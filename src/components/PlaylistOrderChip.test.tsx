import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import PlaylistOrderChip from "./PlaylistOrderChip";

afterEach(cleanup);

describe("PlaylistOrderChip", () => {
  it("says custom order when not sorted", () => {
    const { container } = render(
      <PlaylistOrderChip sortLabel={null} onBackToCustom={vi.fn()} />,
    );
    expect(container.textContent).toBe("Custom order · drag to rearrange");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("names the sort and goes back to custom order", () => {
    const onBackToCustom = vi.fn();
    const { container } = render(
      <PlaylistOrderChip sortLabel="Artist" onBackToCustom={onBackToCustom} />,
    );
    expect(container.textContent).toBe(
      "Sorted by Artist · Back to custom order",
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Back to custom order" }),
    );
    expect(onBackToCustom).toHaveBeenCalledTimes(1);
  });
});
