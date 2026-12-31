import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { useNavigation } from "./useNavigation";
import { drawerOpenAtom, maximizedPlayerAtom } from "../atoms/ui";
import { currentViewAtom } from "../atoms/navigation";
import { scrollKey } from "../lib/scrollMemory";
import type { ProfilePlaylist } from "../types";

describe("useNavigation overlay dismissal", () => {
  beforeEach(() => {
    // Don't mutate real jsdom history between cases.
    vi.spyOn(window.history, "pushState").mockImplementation(() => {});
  });

  function setup() {
    const store = createStore();
    store.set(drawerOpenAtom, true);
    store.set(maximizedPlayerAtom, true);
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>{children}</Provider>
    );
    const { result } = renderHook(() => useNavigation(), { wrapper });
    return { store, result };
  }

  it("closes the queue drawer and fullscreen player when navigating to an album", () => {
    const { store, result } = setup();
    act(() => {
      result.current.navigateToAlbum(123);
    });
    expect(store.get(drawerOpenAtom)).toBe(false);
    expect(store.get(maximizedPlayerAtom)).toBe(false);
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "album",
      albumId: 123,
    });
  });

  it("closes overlays when navigating to an artist", () => {
    const { store, result } = setup();
    act(() => {
      result.current.navigateToArtist(7, { name: "Artist" });
    });
    expect(store.get(drawerOpenAtom)).toBe(false);
    expect(store.get(maximizedPlayerAtom)).toBe(false);
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "artist",
      artistId: 7,
    });
  });
});

describe("useNavigation profile playlists", () => {
  beforeEach(() => {
    vi.spyOn(window.history, "pushState").mockImplementation(() => {});
  });

  it("navigates to the profile playlists view with the passed list and name", () => {
    const store = createStore();
    store.set(drawerOpenAtom, true);
    store.set(maximizedPlayerAtom, true);
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>{children}</Provider>
    );
    const { result } = renderHook(() => useNavigation(), { wrapper });

    const playlists: ProfilePlaylist[] = [
      { id: "p1", title: "First" },
      { id: "p2", title: "Second" },
    ];
    act(() => {
      result.current.navigateToProfilePlaylists(playlists, "Alice");
    });

    expect(store.get(drawerOpenAtom)).toBe(false);
    expect(store.get(maximizedPlayerAtom)).toBe(false);
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "profilePlaylists",
      profileName: "Alice",
      playlists,
    });
  });
});

describe("useNavigation scroll memory stamping", () => {
  it("stamps the pushed view so the entry can own a scroll offset", () => {
    const spy = vi
      .spyOn(window.history, "pushState")
      .mockImplementation(() => {});
    const store = createStore();
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>{children}</Provider>
    );
    const { result } = renderHook(() => useNavigation(), { wrapper });

    const callsBefore = spy.mock.calls.length;
    act(() => {
      result.current.navigateToAlbum(42);
    });

    expect(scrollKey(store.get(currentViewAtom))).not.toBe(null);
    expect(spy).toHaveBeenCalledTimes(callsBefore + 1);
    const pushed = spy.mock.calls[callsBefore][0] as { __navId?: number };
    expect(pushed.__navId).toBe(store.get(currentViewAtom).__navId);
  });
});

describe("useNavigation save for later", () => {
  beforeEach(() => {
    vi.spyOn(window.history, "pushState").mockImplementation(() => {});
  });

  it("navigates to the save for later view and closes overlays", () => {
    const store = createStore();
    store.set(drawerOpenAtom, true);
    store.set(maximizedPlayerAtom, true);
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>{children}</Provider>
    );
    const { result } = renderHook(() => useNavigation(), { wrapper });

    act(() => {
      result.current.navigateToSaveForLater();
    });

    expect(store.get(drawerOpenAtom)).toBe(false);
    expect(store.get(maximizedPlayerAtom)).toBe(false);
    expect(store.get(currentViewAtom)).toMatchObject({ type: "saveForLater" });
  });
});

describe("useNavigation local", () => {
  const LOCAL_ALBUM = 2 ** 52 + 7;

  beforeEach(() => {
    vi.spyOn(window.history, "pushState").mockImplementation(() => {});
  });

  function open(go: (nav: ReturnType<typeof useNavigation>) => void) {
    const store = createStore();
    store.set(drawerOpenAtom, true);
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>{children}</Provider>
    );
    const { result } = renderHook(() => useNavigation(), { wrapper });
    act(() => go(result.current));
    expect(store.get(drawerOpenAtom)).toBe(false);
    return store.get(currentViewAtom);
  }

  it("opens the Local page, on a tab if asked", () => {
    expect(open((nav) => nav.navigateToLocal())).toMatchObject({
      type: "local",
    });
    expect(open((nav) => nav.navigateToLocal("albums"))).toMatchObject({
      type: "local",
      tab: "albums",
    });
  });

  it("opens a local album, also through navigateToAlbum", () => {
    const view = { type: "localAlbum", albumId: LOCAL_ALBUM };
    expect(open((nav) => nav.navigateToLocalAlbum(LOCAL_ALBUM))).toMatchObject(
      view,
    );
    expect(
      open((nav) => nav.navigateToAlbum(LOCAL_ALBUM, { title: "Mine" })),
    ).toMatchObject(view);
  });
});
