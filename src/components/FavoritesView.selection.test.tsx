import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider } from "jotai";
import { ToastProvider } from "../contexts/ToastContext";
import { PageScrollProvider } from "../contexts/PageScrollContext";
import { favoriteTrackIdsAtom } from "../atoms/favorites";
import { mkTrack, signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../hooks/useAuth", () => ({
  useAuth: () => ({ authTokens: { user_id: 42 } }),
}));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
    navigateToMix: vi.fn(),
    navigateToExplore: vi.fn(),
    navigateToExplorePage: vi.fn(),
  }),
}));

const api = vi.hoisted(() => ({
  getFavoriteTracks: vi.fn(),
  getFavoriteVideos: vi.fn(),
}));
vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

import FavoritesView from "./FavoritesView";

class StubResizeObserver {
  constructor(private cb: (entries: unknown[], obs: unknown) => void) {}
  observe() {
    this.cb([{ borderBoxSize: [{ inlineSize: 800, blockSize: 480 }] }], this);
  }
  disconnect() {}
  unobserve() {}
}

class StubIntersectionObserver {
  observe() {}
  disconnect() {}
  unobserve() {}
  takeRecords() {
    return [];
  }
}

function fakeViewport(el: HTMLElement, height: number) {
  Object.defineProperty(el, "clientHeight", { get: () => height });
  Object.defineProperty(el, "offsetHeight", { get: () => height });
  el.getBoundingClientRect = () =>
    ({ top: 0, left: 0, width: 800, height }) as DOMRect;
}

let scroller: HTMLElement;
let slot: HTMLElement;

const tracks = [1, 2, 3].map((id) =>
  mkTrack(id, { title: `Song ${id}`, itemUuid: undefined }),
);

const rowFor = (title: string) =>
  screen.getByText(title).closest("[data-row-key]") as HTMLElement;

const selectedCount = () =>
  slot.querySelector("[title$=' selected']")?.getAttribute("title");

describe("FavoritesView selection", () => {
  beforeEach(() => {
    api.getFavoriteTracks.mockResolvedValue({
      items: tracks,
      totalNumberOfItems: tracks.length,
      offset: 0,
      limit: 100,
    });
    api.getFavoriteVideos.mockResolvedValue([]);
    scroller = document.createElement("div");
    slot = document.createElement("div");
    scroller.appendChild(slot);
    document.body.appendChild(scroller);
    fakeViewport(scroller, 480);
    vi.stubGlobal("ResizeObserver", StubResizeObserver);
    vi.stubGlobal("IntersectionObserver", StubIntersectionObserver);
  });

  afterEach(() => {
    cleanup();
    scroller.remove();
    vi.unstubAllGlobals();
    localStorage.clear();
  });

  it("a selected song that is unloved leaves the selection", async () => {
    const store = signedIn(42);
    store.set(favoriteTrackIdsAtom, new Set([1, 2, 3]));
    render(
      <Provider store={store}>
        <PageScrollProvider element={scroller} overlay={slot}>
          <ToastProvider>
            <FavoritesView onBack={vi.fn()} />
          </ToastProvider>
        </PageScrollProvider>
      </Provider>,
    );
    await screen.findByText("Song 3");
    fireEvent.click(rowFor("Song 1"), { ctrlKey: true });
    fireEvent.click(rowFor("Song 2"), { ctrlKey: true });
    expect(selectedCount()).toBe("2 selected");

    act(() => store.set(favoriteTrackIdsAtom, new Set([1, 3])));
    await waitFor(() => expect(screen.queryByText("Song 2")).toBeNull());
    expect(selectedCount()).toBe("1 selected");

    act(() => store.set(favoriteTrackIdsAtom, new Set([3])));
    await waitFor(() => expect(screen.queryByText("Song 1")).toBeNull());
    expect(slot.querySelector("[data-selection-pill]")).toBeNull();
  });
});
