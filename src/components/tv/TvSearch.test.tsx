import { beforeEach, expect, it, vi } from "vitest";
import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { SearchResults, TidalVideo } from "../../types";
import TvSearch from "./TvSearch";
import { offlineText } from "./tvErrorText";
import { menuForElement } from "./tvMenu";
import {
  deferred,
  mkTrack,
  pressKey,
  range,
  renderTv,
  setupTvTest,
  stubLayout,
} from "./tvTestUtils";

setupTvTest();
const searchTidal = vi.hoisted(() =>
  vi.fn(
    (_query: string, _limit?: number): Promise<SearchResults> =>
      new Promise(() => {}),
  ),
);
vi.mock("../../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/tidal")>()),
  searchTidal,
}));
beforeEach(() => {
  searchTidal.mockReset();
});
const stored = () =>
  JSON.parse(localStorage.getItem("sone.search-history") ?? "[]");
const vid = (i: number) =>
  ({ id: i, title: `Video ${i}`, imageId: "v", duration: 60 }) as TidalVideo;
const cardIn = (row: string, title: string) =>
  within(screen.getByRole("heading", { name: row }).closest("section")!)
    .getByText(title)
    .closest("button")!;
const oneTrack = () =>
  ({
    tracks: [mkTrack(1)],
    artists: [],
    albums: [],
    playlists: [],
    videos: [],
  }) as unknown as SearchResults;
it("does not pull typing out of an open prompt", () => {
  renderTv(
    <>
      <TvSearch />
      <div data-tv-modal>
        <button>ok</button>
      </div>
    </>,
  );
  const ok = screen.getByText("ok");
  ok.focus();
  pressKey(ok, { key: "a" });
  expect(document.activeElement).toBe(ok);
  expect(
    (screen.getByPlaceholderText("Search TIDAL") as HTMLInputElement).value,
  ).toBe("");
});
it("shows recent searches and re-runs one", async () => {
  localStorage.setItem("sone.search-history", JSON.stringify(["miles davis"]));
  renderTv(<TvSearch />);
  fireEvent.click(await screen.findByRole("button", { name: "miles davis" }));
  expect((screen.getByRole("textbox") as HTMLInputElement).value).toBe(
    "miles davis",
  );
});
it("shows no recent searches when there are none", () => {
  renderTv(<TvSearch />);
  expect(screen.queryByText("Recent searches")).toBeNull();
  expect(
    screen.queryByRole("button", { name: "Clear recent searches" }),
  ).toBeNull();
});
// Recent-search queries are words of several letters: the on-screen keyboard is always rendered, and its letter keys
// are buttons named "a", "b", …, so one-letter queries would match those keys.
it("removes a recent search from its menu", async () => {
  localStorage.setItem(
    "sone.search-history",
    JSON.stringify(["jazz", "blues"]),
  );
  renderTv(<TvSearch />);
  const spec = menuForElement(
    await screen.findByRole("button", { name: "jazz" }),
  )!();
  const remove = spec.items.find(
    (i) => i.label === "Remove from recent searches",
  )!;
  act(() => void remove.onSelect!());
  expect(screen.queryByRole("button", { name: "jazz" })).toBeNull();
  expect(screen.getByRole("button", { name: "blues" })).toBeTruthy();
  expect(stored()).toEqual(["blues"]);
});
it("keeps focus in the list after a removal, and on the keys once it is empty", async () => {
  const restore = stubLayout();
  try {
    localStorage.setItem(
      "sone.search-history",
      JSON.stringify(["jazz", "blues"]),
    );
    const { nav } = renderTv(<TvSearch />);
    const jazz = await screen.findByRole("button", { name: "jazz" });
    jazz.focus();
    act(() => void menuForElement(jazz)!().items[0].onSelect!());
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "blues" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Clear recent searches" }),
    );
    act(
      () => void vi.mocked(nav.openMenu).mock.lastCall![0].items[1].onSelect!(),
    );
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "a" }),
    );
  } finally {
    restore();
  }
});
it("records a search only when it is committed", async () => {
  vi.mocked(searchTidal).mockResolvedValueOnce(oneTrack());
  const { nav } = renderTv(<TvSearch />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "abc" } });
  const card = (await screen.findByText("T1")).closest("button")!;
  expect(stored()).toEqual([]);
  fireEvent.click(card);
  expect(stored()).toEqual(["abc"]);
  expect(nav.run).toHaveBeenCalled();
});
it("opening a result records the query that found it, not newer typing", async () => {
  vi.mocked(searchTidal).mockResolvedValueOnce(oneTrack());
  renderTv(<TvSearch />);
  const box = screen.getByRole("textbox");
  fireEvent.change(box, { target: { value: "abc" } });
  const card = (await screen.findByText("T1")).closest("button")!;
  fireEvent.change(box, { target: { value: "abcd" } });
  fireEvent.click(card);
  expect(stored()).toEqual(["abc"]);
});
it("the keyboard's Search key records the query", () => {
  renderTv(<TvSearch />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "xyz" } });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));
  expect(stored()).toEqual(["xyz"]);
});
it("Enter in the search box records the query, but not while composing", () => {
  renderTv(<TvSearch />);
  const box = screen.getByRole("textbox");
  fireEvent.change(box, { target: { value: "jazz" } });
  expect(fireEvent.keyDown(box, { key: "Enter", isComposing: true })).toBe(
    true,
  );
  expect(stored()).toEqual([]);
  // Prevented, so the keypress cannot activate the result focus moves to.
  expect(fireEvent.keyDown(box, { key: "Enter" })).toBe(false);
  fireEvent.keyDown(box, { key: "Enter", repeat: true });
  expect(stored()).toEqual(["jazz"]);
});
it("clears recent searches after a confirmation that leads with Cancel", async () => {
  localStorage.setItem(
    "sone.search-history",
    JSON.stringify(["jazz", "blues"]),
  );
  const { nav } = renderTv(<TvSearch />);
  fireEvent.click(
    await screen.findByRole("button", { name: "Clear recent searches" }),
  );
  const spec = vi.mocked(nav.openMenu).mock.lastCall![0];
  expect(spec.items.map((i) => i.label)).toEqual(["Cancel", "Clear"]);
  act(() => void spec.items[1].onSelect!());
  expect(screen.queryByRole("button", { name: "jazz" })).toBeNull();
  expect(stored()).toEqual([]);
});
it("the Search key moves focus to the first result, now or once it arrives", async () => {
  const restore = stubLayout();
  try {
    vi.mocked(searchTidal).mockResolvedValueOnce(oneTrack());
    renderTv(<TvSearch />);
    const box = screen.getByRole("textbox");
    const key = screen.getByRole("button", { name: "Search" });
    fireEvent.change(box, { target: { value: "abc" } });
    const card = (await screen.findByText("T1")).closest("button")!;
    key.focus();
    fireEvent.click(key);
    expect(document.activeElement).toBe(card);

    const later = deferred<SearchResults>();
    vi.mocked(searchTidal).mockReturnValueOnce(later.promise);
    fireEvent.change(box, { target: { value: "abcd" } });
    key.focus();
    fireEvent.click(key);
    expect(document.activeElement).toBe(key);
    await waitFor(() => expect(searchTidal).toHaveBeenCalledTimes(2));
    await act(async () =>
      later.resolve({ ...oneTrack(), tracks: [mkTrack(2)] }),
    );
    expect(document.activeElement).toBe(
      screen.getByText("T2").closest("button"),
    );
  } finally {
    restore();
  }
});
it("a late result leaves focus alone once the user has moved on", async () => {
  const restore = stubLayout();
  try {
    const later = deferred<SearchResults>();
    vi.mocked(searchTidal).mockReturnValueOnce(later.promise);
    renderTv(<TvSearch />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "abc" } });
    const key = screen.getByRole("button", { name: "Search" });
    key.focus();
    fireEvent.click(key);
    const other = screen.getByText("b");
    other.focus();
    await waitFor(() => expect(searchTidal).toHaveBeenCalledTimes(1));
    await act(async () => later.resolve(oneTrack()));
    await screen.findByText("T1");
    expect(document.activeElement).toBe(other);
  } finally {
    restore();
  }
});
it("picking a recent search moves it to the top and focus to the Search key", async () => {
  localStorage.setItem(
    "sone.search-history",
    JSON.stringify(["jazz", "miles davis"]),
  );
  renderTv(<TvSearch />);
  const recent = await screen.findByRole("button", { name: "miles davis" });
  recent.focus();
  fireEvent.click(recent);
  expect(document.activeElement).toBe(
    screen.getByRole("button", { name: "Search" }),
  );
  expect(stored()).toEqual(["miles davis", "jazz"]);
});
it("shows top hits and queues the other videos", async () => {
  vi.mocked(searchTidal).mockResolvedValueOnce({
    tracks: [],
    artists: [],
    albums: [],
    playlists: [],
    videos: [vid(1), vid(2)],
    topHits: [{ hitType: "TRACKS", id: 1, title: "Song", track: mkTrack(1) }],
  } as SearchResults);
  const { nav } = renderTv(<TvSearch />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "x" } });
  await screen.findByText("Top hits");
  fireEvent.click(cardIn("Videos", "Video 2"));
  const [action, queue] = vi.mocked(nav.run).mock.lastCall!;
  expect(action).toMatchObject({
    kind: "playTrack",
    track: { id: 2, itemType: "video" },
  });
  expect(queue).toMatchObject({ type: "search", name: "Search: x" });
  expect(queue!.tracks.map((t) => t.id)).toEqual([1, 2]);
});
it("plays a top hit on its own and badges explicit results", async () => {
  vi.mocked(searchTidal).mockResolvedValueOnce({
    tracks: [mkTrack(2)],
    artists: [],
    playlists: [],
    videos: [],
    albums: [{ id: 4, title: "LP", cover: "c", explicit: true }],
    topHits: [{ hitType: "TRACKS", id: 1, title: "Song", track: mkTrack(1) }],
  } as unknown as SearchResults);
  const { nav } = renderTv(<TvSearch />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "x" } });
  await screen.findByText("Top hits");
  fireEvent.click(cardIn("Top hits", "T1"));
  const [action, queue] = vi.mocked(nav.run).mock.lastCall!;
  expect(action).toMatchObject({ kind: "playTrack", track: { id: 1 } });
  expect(queue!.tracks).toEqual([]);
  expect(within(cardIn("Albums", "LP")).getByText("E")).toBeTruthy();
});
it("searches 50 per kind and caps rows with View all", async () => {
  vi.mocked(searchTidal).mockResolvedValueOnce({
    tracks: range(30).map((i) => mkTrack(i + 1)),
    artists: [],
    albums: [],
    playlists: [],
    videos: [],
  } as SearchResults);
  const { nav } = renderTv(<TvSearch />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "x" } });
  const heading = await screen.findByRole("heading", { name: "Tracks" });
  expect(searchTidal).toHaveBeenCalledWith("x", 50);
  const cards = within(heading.closest("section")!).getAllByRole("button");
  expect(cards).toHaveLength(13);
  fireEvent.click(cards[12]);
  expect(vi.mocked(nav.run).mock.lastCall![0]).toEqual({
    kind: "open",
    view: {
      type: "searchResults",
      query: "x",
      what: "tracks",
      title: "Tracks",
    },
  });
  expect(stored()).toEqual(["x"]);
});
it("a failed search offers Try again, which asks again and moves focus to the results", async () => {
  const restore = stubLayout();
  try {
    vi.mocked(searchTidal)
      .mockRejectedValueOnce({ kind: "Network", message: "offline" })
      .mockResolvedValueOnce(oneTrack());
    renderTv(<TvSearch />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "abc" } });
    const again = await screen.findByRole("button", { name: "Try again" });
    again.focus();
    fireEvent.click(again);
    const card = (await screen.findByText("T1")).closest("button")!;
    expect(document.activeElement).toBe(card);
    expect(searchTidal).toHaveBeenCalledTimes(2);
    expect(searchTidal.mock.lastCall![0]).toBe("abc");
  } finally {
    restore();
  }
});
it("the Search key asks again for a failed search", async () => {
  vi.mocked(searchTidal)
    .mockRejectedValueOnce({ kind: "Network", message: "offline" })
    .mockResolvedValueOnce(oneTrack());
  renderTv(<TvSearch />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "abc" } });
  await screen.findByRole("button", { name: "Try again" });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));
  expect(await screen.findByText("T1")).toBeTruthy();
  expect(searchTidal).toHaveBeenCalledTimes(2);
  expect(stored()).toEqual(["abc"]);
});
const offline = {
  kind: "Network",
  message:
    "error sending request for url (https://api.tidal.com/v2/search?query=abc)",
};
it("offline, says so in plain words and offers Try again", async () => {
  vi.mocked(searchTidal).mockRejectedValueOnce(offline);
  renderTv(<TvSearch />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "abc" } });
  expect(await screen.findByRole("button", { name: "Try again" })).toBeTruthy();
  expect(screen.getByText(offlineText())).toBeTruthy();
  expect(screen.queryByText(/error sending request/)).toBeNull();
});
it("asks one search at a time, then only the latest query", async () => {
  vi.useFakeTimers();
  const first = deferred<SearchResults>();
  vi.mocked(searchTidal)
    .mockReturnValueOnce(first.promise)
    .mockResolvedValueOnce({ ...oneTrack(), tracks: [mkTrack(2)] });
  renderTv(<TvSearch />);
  const box = screen.getByRole("textbox");
  const type = (value: string) => {
    fireEvent.change(box, { target: { value } });
    act(() => void vi.advanceTimersByTime(500));
  };
  type("ab");
  type("abc");
  type("abcd");
  expect(searchTidal.mock.calls.map(([q]) => q)).toEqual(["ab"]);
  await act(async () => first.resolve(oneTrack()));
  await act(async () => {});
  expect(searchTidal.mock.calls.map(([q]) => q)).toEqual(["ab", "abcd"]);
  expect(screen.getByText("T2")).toBeTruthy();
});
it("a query typed away while another runs is never asked", async () => {
  vi.useFakeTimers();
  const first = deferred<SearchResults>();
  vi.mocked(searchTidal).mockReturnValueOnce(first.promise);
  renderTv(<TvSearch />);
  const box = screen.getByRole("textbox");
  fireEvent.change(box, { target: { value: "ab" } });
  act(() => void vi.advanceTimersByTime(500));
  fireEvent.change(box, { target: { value: "abc" } });
  act(() => void vi.advanceTimersByTime(500));
  fireEvent.change(box, { target: { value: "" } });
  await act(async () => first.resolve(oneTrack()));
  act(() => void vi.advanceTimersByTime(500));
  expect(searchTidal).toHaveBeenCalledTimes(1);
});
it("Try again shows it is asking, and keeps focus until the answer moves it", async () => {
  const restore = stubLayout();
  try {
    const second = deferred<SearchResults>();
    const third = deferred<SearchResults>();
    vi.mocked(searchTidal)
      .mockRejectedValueOnce(offline)
      .mockReturnValueOnce(second.promise)
      .mockReturnValueOnce(third.promise);
    renderTv(<TvSearch />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "abc" } });
    const again = await screen.findByRole("button", { name: "Try again" });
    again.focus();
    fireEvent.click(again);
    expect(screen.getByRole("status", { name: "Trying again" })).toBeTruthy();
    expect(screen.queryByText(offlineText())).toBeNull();
    expect(document.activeElement).toBe(again);
    // Pressed again while asking: no second request.
    fireEvent.click(again);
    expect(searchTidal).toHaveBeenCalledTimes(2);

    await act(async () => second.reject(offline));
    expect(screen.getByText(offlineText())).toBeTruthy();
    expect(screen.queryByRole("status", { name: "Trying again" })).toBeNull();
    expect(document.activeElement).toBe(again);

    fireEvent.click(again);
    expect(searchTidal).toHaveBeenCalledTimes(3);
    await act(async () => third.resolve(oneTrack()));
    expect(document.activeElement).toBe(
      screen.getByText("T1").closest("button"),
    );
  } finally {
    restore();
  }
});
