import { afterEach, describe, it, expect, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve()),
}));

import { invoke } from "@tauri-apps/api/core";
import { PrivateSessionButton } from "./PlayerBar";
import { privateSessionAtom } from "../atoms/session";

const invokeMock = vi.mocked(invoke);

function renderButton() {
  const store = createStore();
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>{children}</Provider>
  );
  return { store, ...render(<PrivateSessionButton />, { wrapper }) };
}

describe("PlayerBar private session toggle", () => {
  afterEach(() => {
    cleanup();
    invokeMock.mockClear();
  });

  it("toggles the atom and tells the backend", () => {
    const { store } = renderButton();
    const button = screen.getByRole("button", { name: "Private session" });
    expect(button.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(button);

    expect(store.get(privateSessionAtom)).toBe(true);
    expect(invokeMock).toHaveBeenCalledWith("set_private_session", {
      enabled: true,
    });
    expect(
      screen
        .getByRole("button", { name: "Private session" })
        .getAttribute("aria-pressed"),
    ).toBe("true");

    fireEvent.click(screen.getByRole("button", { name: "Private session" }));
    expect(store.get(privateSessionAtom)).toBe(false);
    expect(invokeMock).toHaveBeenLastCalledWith("set_private_session", {
      enabled: false,
    });
  });
});
