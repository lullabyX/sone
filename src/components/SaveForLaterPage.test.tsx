import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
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

const api = vi.hoisted(() => ({
  getSaveForLaterPage: vi.fn(),
  getSaveForLaterIds: vi.fn(),
}));
const playback = vi.hoisted(() => ({ playFromSource: vi.fn() }));

vi.mock("../hooks/usePlaybackActions", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("../hooks/usePlaybackActions")>();
  return {
    ...actual,
    usePlaybackActions: () => ({
      ...actual.usePlaybackActions(),
      playFromSource: playback.playFromSource,
    }),
  };
});

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

import SaveForLaterPage from "./SaveForLaterPage";

const page = { ...saveForLaterFixture, nextCursor: null };
const allKeys = () =>
  new Set(parseSaveForLaterPage(saveForLaterFixture).items.map((i) => i.key));

type ObserverCallback = (entries: { isIntersecting: boolean }[]) => void;

/** Fires once on observe while `inView`, like a real observer whose target is already in view. */
let inView = true;
class StubIntersectionObserver {
  private live = true;
  constructor(private cb: ObserverCallback) {}
  observe() {
    queueMicrotask(() => {
      if (this.live && inView) this.cb([{ isIntersecting: true }]);
    });
  }
  disconnect() {
    this.live = false;
  }
  unobserve() {}
}

const ref = (type: string, id: string) => ({
  id,
  type,
  meta: { addedAt: "2026-12-03T00:00:00Z" },
});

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
    api.getSaveForLaterIds.mockReset();
    api.getSaveForLaterIds.mockReturnValue(new Promise(() => {}));
    for (const fn of Object.values(nav)) fn.mockReset();
    playback.playFromSource.mockReset();
    inView = true;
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
      expect.objectContaining({ title: "Freesol", subtitle: "Seven Lions" }),
    );
  });

  it("shows and records an item missing from the startup keys", async () => {
    const store = setup(without("artists:5386709"));
    expect(await screen.findByText("Halsey")).toBeTruthy();
    expect(store.get(saveForLaterKeysAtom)?.has("artists:5386709")).toBe(true);
  });

  it("keeps null keys null after a fetch", async () => {
    const store = setup(null);
    await screen.findByText("Halsey");
    expect(store.get(saveForLaterKeysAtom)).toBeNull();
  });

  it("loads the saved ids when the keys are not loaded", async () => {
    api.getSaveForLaterIds.mockResolvedValue([{ type: "tracks", id: "42" }]);
    const store = setup(null);
    await waitFor(() =>
      expect(store.get(saveForLaterKeysAtom)).toBeInstanceOf(Set),
    );
    expect(store.get(saveForLaterKeysAtom)?.has("tracks:42")).toBe(true);
    await screen.findByText("Halsey");
    await waitFor(() =>
      expect(store.get(saveForLaterKeysAtom)?.has("artists:5386709")).toBe(
        true,
      ),
    );
  });

  it("leaves the keys null when the saved ids fail to load", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    api.getSaveForLaterIds.mockRejectedValue(new Error("offline"));
    const store = setup(null);
    await waitFor(() => expect(error).toHaveBeenCalled());
    expect(store.get(saveForLaterKeysAtom)).toBeNull();
    error.mockRestore();
  });

  it("does not fetch the saved ids when the keys are loaded", async () => {
    setup();
    await screen.findByText("Halsey");
    expect(api.getSaveForLaterIds).not.toHaveBeenCalled();
  });

  it("plays a track from the visible saved tracks", async () => {
    api.getSaveForLaterPage.mockResolvedValue({
      ...page,
      data: [...page.data, ref("tracks", "1")],
      included: [
        ...page.included,
        { id: "1", type: "tracks", attributes: { title: "Second", duration: "PT1M" } },
      ],
    });
    const store = setup();
    await screen.findByText("Second");
    act(() => {
      const next = new Set(store.get(saveForLaterKeysAtom));
      next.delete("tracks:1");
      store.set(saveForLaterKeysAtom, next);
    });
    expect(screen.queryByText("Second")).toBeNull();
    fireEvent.click(screen.getByText("Closer"));
    expect(playback.playFromSource).toHaveBeenCalledTimes(1);
    const [track, all, opts] = playback.playFromSource.mock.calls[0];
    expect(track.id).toBe(360984222);
    expect(all.map((t: { id: number }) => t.id)).toEqual([360984222]);
    expect(opts.source).toMatchObject({
      type: "save-for-later",
      id: "save-for-later",
      name: "Save for Later",
    });
    expect(opts.source.allTracks).toBe(all);
  });

  it("keeps shown items when loading more fails", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    api.getSaveForLaterPage.mockReset();
    api.getSaveForLaterPage
      .mockResolvedValueOnce({ ...page, nextCursor: "c2" })
      .mockRejectedValueOnce({ kind: "Api", message: { status: 500, body: "" } });
    setup();
    await waitFor(() => expect(api.getSaveForLaterPage).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(errorSpy).toHaveBeenCalled());
    expect(screen.getByText("Freesol")).toBeTruthy();
    expect(screen.getByText("Halsey")).toBeTruthy();
    expect(screen.queryByText("Failed to load content")).toBeNull();
    errorSpy.mockRestore();
  });

  it("keeps paging past a page with no new items", async () => {
    api.getSaveForLaterPage.mockReset();
    api.getSaveForLaterPage
      .mockResolvedValueOnce({ ...page, nextCursor: "c2" })
      .mockResolvedValueOnce({ data: [ref("albums", "999")], included: [], nextCursor: "c3" })
      .mockResolvedValueOnce({
        data: [ref("artists", "42")],
        included: [{ id: "42", type: "artists", attributes: { name: "Late Artist" } }],
        nextCursor: null,
      });
    setup();
    expect(await screen.findByText("Late Artist")).toBeTruthy();
    expect(api.getSaveForLaterPage.mock.calls.map((c) => c[0])).toEqual([
      null,
      "c2",
      "c3",
    ]);
  });

  it("requests the next page when a pill has no loaded matches", async () => {
    inView = false;
    api.getSaveForLaterPage.mockReset();
    api.getSaveForLaterPage
      .mockResolvedValueOnce({ ...page, data: page.data.filter((d) => d.type !== "videos"), nextCursor: "c2" })
      .mockReturnValueOnce(new Promise(() => {}));
    setup();
    await screen.findByText("Freesol");
    await act(async () => {});
    expect(api.getSaveForLaterPage).toHaveBeenCalledTimes(1);
    inView = true;
    fireEvent.click(screen.getByRole("button", { name: "Videos" }));
    await waitFor(() => expect(api.getSaveForLaterPage).toHaveBeenCalledTimes(2));
    expect(api.getSaveForLaterPage.mock.calls[1][0]).toBe("c2");
  });

  it("requests the next page after the last visible item is removed", async () => {
    inView = false;
    api.getSaveForLaterPage.mockReset();
    api.getSaveForLaterPage
      .mockResolvedValueOnce({
        data: [ref("artists", "5386709")],
        included: page.included,
        nextCursor: "c2",
      })
      .mockResolvedValueOnce({
        data: [ref("artists", "42")],
        included: [{ id: "42", type: "artists", attributes: { name: "Late Artist" } }],
        nextCursor: null,
      });
    const store = setup();
    await screen.findByText("Halsey");
    await act(async () => {});
    expect(api.getSaveForLaterPage).toHaveBeenCalledTimes(1);
    inView = true;
    act(() => store.set(saveForLaterKeysAtom, without("artists:5386709")));
    expect(await screen.findByText("Late Artist")).toBeTruthy();
    expect(api.getSaveForLaterPage.mock.calls[1][0]).toBe("c2");
  });

  it("shows a skeleton, not the empty message, while more pages remain", async () => {
    api.getSaveForLaterPage.mockReset();
    api.getSaveForLaterPage
      .mockResolvedValueOnce({ data: [], included: [], nextCursor: "c2" })
      .mockReturnValueOnce(new Promise(() => {}));
    setup();
    await waitFor(() => expect(api.getSaveForLaterPage).toHaveBeenCalledTimes(2));
    expect(screen.queryByText("Nothing saved yet")).toBeNull();
  });
});
