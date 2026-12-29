import { afterEach, describe, it, expect, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) =>
    Promise.resolve(
      cmd === "list_audio_devices" ? [{ id: "hw:1", name: "DAC" }] : undefined,
    ),
  ),
}));

import UserMenu from "./UserMenu";
import { ToastProvider } from "../contexts/ToastContext";
import { userNameAtom } from "../atoms/auth";
import {
  bitPerfectAtom,
  exclusiveDeviceAtom,
  exclusiveModeAtom,
  volumeAtom,
} from "../atoms/playback";
import { castTargetAtom } from "../atoms/cast";

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};

async function renderMenu(casting: boolean) {
  const store = createStore();
  store.set(userNameAtom, "Alice");
  store.set(exclusiveModeAtom, true);
  store.set(bitPerfectAtom, true);
  store.set(exclusiveDeviceAtom, "hw:1");
  store.set(volumeAtom, 0.4);
  if (casting) store.set(castTargetAtom, DEVICE);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  render(<UserMenu />, { wrapper });
  fireEvent.click(screen.getByTitle("Account"));
  await act(async () => {});
  vi.mocked(invoke).mockClear();
  return store;
}

const row = (label: string) =>
  screen.getByText(label).closest("button") as HTMLButtonElement;

describe("UserMenu while casting", () => {
  afterEach(cleanup);

  it("exclusive and bit-perfect disabled with Not used while casting", async () => {
    const store = await renderMenu(true);
    for (const label of ["Exclusive output", "Bit-perfect"]) {
      expect(row(label).disabled).toBe(true);
      expect(row(label).textContent).toContain("Not used while casting");
      fireEvent.click(row(label));
    }
    expect(store.get(exclusiveModeAtom)).toBe(true);
    expect(store.get(bitPerfectAtom)).toBe(true);
    expect(store.get(volumeAtom)).toBe(0.4);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("both stay enabled on this computer", async () => {
    await renderMenu(false);
    for (const label of ["Exclusive output", "Bit-perfect"]) {
      expect(row(label).disabled).toBe(false);
      expect(row(label).textContent).not.toContain("Not used while casting");
    }
  });
});
