import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useInfiniteScroll } from "./useInfiniteScroll";

type Page = { items: string[]; totalNumberOfItems: number; cursor?: string };
type Fetch = (
  offset: number,
  limit: number,
  cursor: string | null,
) => Promise<Page>;
type Call = {
  sort: string;
  cursor: string | null;
  resolve: (page: Page) => void;
  reject: (err: Error) => void;
};

let scrollToEnd: () => void;

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(cb: (entries: { isIntersecting: boolean }[]) => void) {
        scrollToEnd = () => cb([{ isIntersecting: true }]);
      }
      observe() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const last = (name: string): Page => ({
  items: [`${name}1`],
  totalNumberOfItems: 1,
});
const withMore = (name: string): Page => ({
  items: [`${name}1`, `${name}2`],
  totalNumberOfItems: 9,
  cursor: name,
});

/** A list sorted by A, whose replies are given by hand. */
function setup() {
  const calls: Call[] = [];
  const fetchers = new Map<string, Fetch>();
  for (const sort of ["A", "B"])
    fetchers.set(
      sort,
      (_offset, _limit, cursor) =>
        new Promise((resolve, reject) =>
          calls.push({ sort, cursor, resolve, reject }),
        ),
    );
  const seen: { list?: ReturnType<typeof useInfiniteScroll<string>> } = {};
  const onRender = (list: ReturnType<typeof useInfiniteScroll<string>>) => {
    seen.list = list;
  };
  function List({ sort, enabled }: { sort: string; enabled: boolean }) {
    const list = useInfiniteScroll<string>({
      fetchPage: fetchers.get(sort)!,
      pageSize: 2,
      enabled,
      resetKey: sort,
    });
    onRender(list);
    return <div ref={list.sentinelRef} />;
  }
  const view = render(<List sort="A" enabled />);
  return {
    calls,
    list: () => seen.list!,
    show: (sort: string, enabled = true) =>
      view.rerender(<List sort={sort} enabled={enabled} />),
    reply: (sort: string, page: Page | Error, nth = 0) =>
      act(async () => {
        const call = calls.filter((c) => c.sort === sort)[nth];
        if (page instanceof Error) call.reject(page);
        else call.resolve(page);
      }),
  };
}

it("the newest sort wins when the older one arrives last", async () => {
  const { list, show, reply } = setup();
  show("B");
  await reply("B", last("b"));
  await reply("A", last("a"));
  expect(list().items).toEqual(["b1"]);
});

it("an older result doesn't end loading for the newer one", async () => {
  const { list, show, reply } = setup();
  show("B");
  await reply("A", last("a"));
  expect(list().isInitialLoading).toBe(true);
  expect(list().items).toEqual([]);
});

it("an older failure doesn't stop the newer list", async () => {
  const { list, show, reply } = setup();
  show("B");
  await reply("B", withMore("b"));
  await reply("A", new Error("offline"));
  expect(list().hasMore).toBe(true);
});

it("the next page uses the newest list's cursor", async () => {
  const { calls, show, reply } = setup();
  show("B");
  await reply("B", withMore("b"));
  await reply("A", withMore("a"));
  await act(async () => scrollToEnd());
  expect(calls[2]).toMatchObject({ sort: "B", cursor: "b" });
});

it("re-sorting while the next page loads leaves no loading row", async () => {
  const { list, show, reply } = setup();
  await reply("A", withMore("a"));
  await act(async () => scrollToEnd());
  expect(list().isLoadingMore).toBe(true);
  show("B");
  await reply("B", last("b"));
  await reply("A", withMore("a"), 1);
  expect(list().items).toEqual(["b1"]);
  expect(list().isLoadingMore).toBe(false);
});

it("switching the tab off and on ignores the first load", async () => {
  const { list, show, reply } = setup();
  show("A", false);
  show("A");
  await reply("A", last("second"), 1);
  await reply("A", last("first"));
  expect(list().items).toEqual(["second1"]);
});
