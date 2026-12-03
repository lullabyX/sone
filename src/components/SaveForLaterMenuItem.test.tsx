import type { PropsWithChildren } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { saveForLaterKeysAtom } from "../atoms/saveForLater";
import { ToastProvider } from "../contexts/ToastContext";
import SaveForLaterMenuItem from "./SaveForLaterMenuItem";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

const album = { type: "albums" as const, id: "1" };

function setup(keys: Set<string> | null) {
  const store = createStore();
  store.set(saveForLaterKeysAtom, keys);
  const onDone = vi.fn();
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  const utils = render(
    <SaveForLaterMenuItem
      target={album}
      label="Dark Side"
      className="menu-item"
      onDone={onDone}
    />,
    { wrapper },
  );
  return { ...utils, store, onDone };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(() => Promise.resolve(undefined));
});

afterEach(() => cleanup());

describe("SaveForLaterMenuItem", () => {
  it("shows Save for Later when not saved", () => {
    setup(new Set());
    expect(screen.getByRole("button").textContent).toBe("Save for Later");
  });

  it("shows Remove when saved", () => {
    setup(new Set(["albums:1"]));
    expect(screen.getByRole("button").textContent).toBe(
      "Remove from Save for Later",
    );
  });

  it("saves and toasts", async () => {
    const { onDone } = setup(new Set());
    await act(async () => {
      fireEvent.click(screen.getByRole("button"));
    });
    expect(invoke).toHaveBeenCalledWith("add_to_save_for_later", {
      items: [album],
    });
    expect(screen.getByText('Saved "Dark Side" for later')).toBeTruthy();
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("removes and toasts", async () => {
    const { onDone } = setup(new Set(["albums:1"]));
    await act(async () => {
      fireEvent.click(screen.getByRole("button"));
    });
    expect(invoke).toHaveBeenCalledWith("remove_from_save_for_later", {
      items: [album],
    });
    expect(
      screen.getByText('Removed "Dark Side" from Save for Later'),
    ).toBeTruthy();
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("disables while pending and toasts error", async () => {
    vi.mocked(invoke).mockImplementation(() => new Promise(() => {}));
    const { onDone } = setup(new Set());
    const button = screen.getByRole("button") as HTMLButtonElement;
    await act(async () => {
      fireEvent.click(button);
    });
    expect(button.disabled).toBe(true);
    fireEvent.click(button);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(onDone).not.toHaveBeenCalled();
  });

  it("keeps the clicked action's label while pending", async () => {
    vi.mocked(invoke).mockImplementation(() => new Promise(() => {}));
    const { container } = setup(new Set());
    await act(async () => {
      fireEvent.click(screen.getByRole("button"));
    });
    expect(screen.getByRole("button").textContent).toBe("Save for Later");
    expect(container.querySelector(".animate-spin")).toBeTruthy();
  });

  it("toasts error when the request fails", async () => {
    vi.mocked(invoke).mockImplementation(() =>
      Promise.reject(new Error("boom")),
    );
    const { onDone, store } = setup(new Set());
    await act(async () => {
      fireEvent.click(screen.getByRole("button"));
    });
    expect(screen.getByText("Failed to update Save for Later")).toBeTruthy();
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(store.get(saveForLaterKeysAtom)?.has("albums:1")).toBe(false);
  });

  it("skips onDone after unmount mid-request", async () => {
    let resolve!: () => void;
    vi.mocked(invoke).mockImplementation(
      () => new Promise<undefined>((r) => (resolve = () => r(undefined))),
    );
    const { onDone, unmount } = setup(new Set());
    await act(async () => {
      fireEvent.click(screen.getByRole("button"));
    });
    unmount();
    await act(async () => {
      resolve();
    });
    expect(onDone).not.toHaveBeenCalled();
  });
});
