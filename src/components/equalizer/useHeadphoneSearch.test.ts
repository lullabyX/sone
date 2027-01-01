import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import { useHeadphoneSearch } from "./useHeadphoneSearch";

afterEach(() => vi.mocked(invoke).mockReset());

it("finds what is typed in the moment the lists arrive", async () => {
  let arrive = (_: object) => {};
  const lists = new Promise<object>((resolve) => (arrive = resolve));
  const { result } = renderHook(() => useHeadphoneSearch());
  const sent: string[] = [];
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd !== "eq_search") return lists;
    const { query } = args as { query: string };
    sent.push(query);
    // The first search has left, and nothing was rendered since.
    if (query === "h") result.current.type("hd");
    return [{ id: query, name: query }];
  });
  await act(async () => result.current.type("h"));
  expect(result.current.isLoading).toBe(true);
  await act(async () => arrive({ incomplete: false }));
  expect(sent).toEqual(["h", "hd"]);
  expect(result.current.isCurrent).toBe(true);
  expect(result.current.hits).toEqual([{ id: "hd", name: "hd" }]);
});
