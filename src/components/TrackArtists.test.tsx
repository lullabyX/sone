import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";

import { TrackArtists } from "./TrackArtists";
import { currentViewAtom } from "../atoms/navigation";

afterEach(cleanup);

function setup(artists: { id: number; name: string }[]) {
  const store = createStore();
  const onRow = vi.fn();
  const { container } = render(
    <Provider store={store}>
      <p onClick={onRow}>
        <TrackArtists
          artists={artists}
          className="hover:underline cursor-pointer"
        />
      </p>
    </Provider>,
  );
  return { store, onRow, container };
}

it("shows an artist without an id as plain text", () => {
  const { store, onRow, container } = setup([{ id: 0, name: "Mine" }]);
  const before = store.get(currentViewAtom);
  expect(container.innerHTML).not.toMatch(/cursor-pointer|underline/);
  fireEvent.click(screen.getByText("Mine"));
  expect(store.get(currentViewAtom)).toBe(before);
  expect(onRow).toHaveBeenCalledTimes(1);
});

it("links only the artists that have a page", () => {
  const { store, onRow, container } = setup([
    { id: 7, name: "Online" },
    { id: 0, name: "Mine" },
  ]);
  expect(container.textContent).toBe("Online, Mine");
  expect(container.querySelectorAll(".cursor-pointer")).toHaveLength(1);
  fireEvent.click(screen.getByText("Online"));
  expect(store.get(currentViewAtom)).toMatchObject({
    type: "artist",
    artistId: 7,
  });
  expect(onRow).not.toHaveBeenCalled();
});
