import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { ToastProvider } from "../contexts/ToastContext";
import { saveForLaterKeysAtom } from "../atoms/saveForLater";
import { parseSaveForLaterPage } from "../lib/saveForLater";
import { saveForLaterFixture } from "../lib/saveForLater.fixture";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

const nav = vi.hoisted(() => ({
  navigateToPlaylist: vi.fn(),
  navigateToAlbum: vi.fn(),
  navigateToArtist: vi.fn(),
  navigateToMix: vi.fn(),
}));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => nav,
}));

const api = vi.hoisted(() => ({ getSaveForLaterPage: vi.fn() }));

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

import SaveForLaterPage from "./SaveForLaterPage";

const page = { ...saveForLaterFixture, nextCursor: null };
const allKeys = () =>
  new Set(parseSaveForLaterPage(saveForLaterFixture).items.map((i) => i.key));

class StubIntersectionObserver {
  observe() {}
  disconnect() {}
  unobserve() {}
}

function setup(keys: Set<string> | null = allKeys()) {
  const store = createStore();
  store.set(saveForLaterKeysAtom, keys);
  render(
    <Provider store={store}>
      <ToastProvider>
        <SaveForLaterPage />
      </ToastProvider>
    </Provider>,
  );
  return store;
}

const without = (key: string) => {
  const next = allKeys();
  next.delete(key);
  return next;
};

describe("SaveForLaterPage", () => {
  beforeEach(() => {
    api.getSaveForLaterPage.mockReset();
    api.getSaveForLaterPage.mockResolvedValue(page);
    for (const fn of Object.values(nav)) fn.mockReset();
    vi.stubGlobal("IntersectionObserver", StubIntersectionObserver);
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("renders every saved item with type labels", async () => {
    setup();
    expect(await screen.findByText("Freesol")).toBeTruthy();
    expect(screen.getByText("Halsey")).toBeTruthy();
    expect(screen.getByText("Closer")).toBeTruthy();
    expect(screen.getByText("Mix")).toBeTruthy();
    expect(screen.getByText("Artist")).toBeTruthy();
  });

  it("filters by pill", async () => {
    setup();
    await screen.findByText("Freesol");
    fireEvent.click(screen.getByRole("button", { name: "Albums" }));
    expect(
      screen.getByText(
        "The Dark Side Of The Moon (50th Anniversary) [2023 Remaster]",
      ),
    ).toBeTruthy();
    expect(screen.queryByText("Halsey")).toBeNull();
  });

  it("shows all items when keys are not loaded", async () => {
    setup(null);
    await screen.findByText("Freesol");
    expect(screen.getAllByRole("img")).toHaveLength(6);
  });

  it("hides an item once its key leaves the atom", async () => {
    const store = setup();
    await screen.findByText("Halsey");
    act(() => store.set(saveForLaterKeysAtom, without("artists:5386709")));
    expect(screen.queryByText("Halsey")).toBeNull();
    expect(screen.getByText("Freesol")).toBeTruthy();
  });

  it("removing last album shows filtered empty state", async () => {
    const store = setup();
    await screen.findByText("Freesol");
    fireEvent.click(screen.getByRole("button", { name: "Albums" }));
    act(() => store.set(saveForLaterKeysAtom, without("albums:282500342")));
    expect(screen.getByText("No albums saved")).toBeTruthy();
  });

  it("empty page", async () => {
    api.getSaveForLaterPage.mockResolvedValue({
      data: [],
      included: [],
      nextCursor: null,
    });
    setup();
    expect(await screen.findByText("Nothing saved yet")).toBeTruthy();
    expect(
      screen.getByText("Use Save for Later in any menu to keep something here."),
    ).toBeTruthy();
  });

  it("opens a mix", async () => {
    setup();
    fireEvent.click(await screen.findByText("Freesol"));
    expect(nav.navigateToMix).toHaveBeenCalledWith(
      "0018a730b22362afee1db40a1f0d38",
      expect.anything(),
    );
  });
});
