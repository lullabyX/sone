import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { saveForLaterKeysAtom } from "../atoms/saveForLater";
import { currentViewAtom } from "../atoms/navigation";
import type { AppView } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

const nav = vi.hoisted(() => ({ navigateToSaveForLater: vi.fn() }));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => nav,
}));

import SaveForLaterNavButton from "./SaveForLaterNavButton";

function renderButton(opts: {
  keys: Set<string> | null;
  isCollapsed?: boolean;
  view?: AppView;
}) {
  const store = createStore();
  store.set(saveForLaterKeysAtom, opts.keys);
  if (opts.view) store.set(currentViewAtom, opts.view);
  return render(
    <Provider store={store}>
      <SaveForLaterNavButton isCollapsed={opts.isCollapsed ?? false} />
    </Provider>,
  );
}

const sevenKeys = new Set(
  Array.from({ length: 7 }, (_, i) => `TRACK:${i + 1}`),
);

describe("SaveForLaterNavButton", () => {
  afterEach(() => {
    cleanup();
    nav.navigateToSaveForLater.mockReset();
  });

  it("shows label and count", () => {
    renderButton({ keys: sevenKeys });
    expect(screen.getByText("Save for Later")).toBeTruthy();
    expect(screen.getByText("7")).toBeTruthy();
  });

  it("hides count when zero or collapsed", () => {
    renderButton({ keys: new Set() });
    expect(screen.queryByText("0")).toBeNull();
    cleanup();

    renderButton({ keys: sevenKeys, isCollapsed: true });
    expect(screen.queryByText("Save for Later")).toBeNull();
    expect(screen.queryByText("7")).toBeNull();
    expect(screen.getByRole("button").getAttribute("title")).toBe(
      "Save for Later",
    );
  });

  it("active on the page", () => {
    renderButton({ keys: sevenKeys });
    expect(screen.getByRole("button").className).not.toContain("bg-th-hl-med");
    cleanup();

    renderButton({ keys: sevenKeys, view: { type: "saveForLater" } });
    expect(screen.getByRole("button").className).toContain("bg-th-hl-med");
  });

  it("navigates on click", () => {
    renderButton({ keys: sevenKeys });
    fireEvent.click(screen.getByRole("button"));
    expect(nav.navigateToSaveForLater).toHaveBeenCalledTimes(1);
  });
});
