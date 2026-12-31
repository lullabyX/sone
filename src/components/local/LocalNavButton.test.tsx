import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { currentViewAtom } from "../../atoms/navigation";
import type { AppView } from "../../types";
import sidebarSrc from "../Sidebar.tsx?raw";

const nav = vi.hoisted(() => ({ navigateToLocal: vi.fn() }));
vi.mock("../../hooks/useNavigation", () => ({ useNavigation: () => nav }));

import LocalNavButton from "./LocalNavButton";

function renderButton(view: AppView, isCollapsed = false) {
  const store = createStore();
  store.set(currentViewAtom, view);
  render(
    <Provider store={store}>
      <LocalNavButton isCollapsed={isCollapsed} />
    </Provider>,
  );
  return screen.getByRole("button", { name: "Local" });
}

afterEach(cleanup);

it("comes right after Save for Later in the sidebar", () => {
  expect(sidebarSrc).toMatch(
    /<SaveForLaterNavButton[^>]*\/>\s*<LocalNavButton[^>]*\/>\s*<\/nav>/,
  );
});

it.each<[AppView, boolean]>([
  [{ type: "local" }, true],
  [{ type: "localAlbum", albumId: 2 ** 52 }, true],
  [{ type: "home" }, false],
  [{ type: "saveForLater" }, false],
])("is highlighted on its own pages only: %j", (view, highlighted) => {
  const { className } = renderButton(view);
  expect(className.includes("bg-th-hl-med")).toBe(highlighted);
});

it("opens the Local page, on no particular tab", () => {
  fireEvent.click(renderButton({ type: "home" }));
  expect(nav.navigateToLocal).toHaveBeenCalledExactlyOnceWith();
});

it("keeps its name when collapsed", () => {
  renderButton({ type: "home" }, true);
  expect(screen.queryByText("Local")).toBeNull();
});
