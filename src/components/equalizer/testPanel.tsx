import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  within,
} from "@testing-library/react";
import { Profiler } from "react";
import { createStore, Provider } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { vi } from "vitest";
import type { EqState, FoundModel, Version } from "../../api/equalizer";
import { receiveEqStateAtom } from "../../atoms/equalizer";
import { ToastProvider } from "../../contexts/ToastContext";
import { useShortcuts } from "../../hooks/useShortcuts";
import PlayerBar from "../PlayerBar";
import { eqState } from "./testState";

type Args = Record<string, unknown>;
type Answer = unknown | ((args: Args) => unknown);

/** What the commands answer; a function gets the arguments. */
export let answers: Record<string, Answer>;
/** The commands sent, without reading the state. */
export let sent: [string, Args][];
export const playPause = vi.fn();
/** React commits in the player bar with its equalizer windows. */
export const commits = { count: 0 };

export const sentBy = (cmd: string) =>
  sent.filter(([c]) => c === cmd).map(([, args]) => args);

/** The test file has to mock `@tauri-apps/api/core`. */
export function mockBackend() {
  answers = {};
  sent = [];
  playPause.mockClear();
}

export interface Later<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: unknown) => void;
}
export function later<T>(): Later<T> {
  const parts = {} as Later<T>;
  parts.promise = new Promise<T>((resolve, reject) =>
    Object.assign(parts, { resolve, reject }),
  );
  return parts;
}

export const byOratory = (id: string, label: string, reduced = false) =>
  ({
    id: `opra:${id}`,
    label,
    credit: {
      maker: "oratory1990",
      measuredBy: null,
      link: `https://example.org/${id}.pdf`,
      viaOpra: true,
    },
    reduced,
  }) satisfies Version;

export const byAutoEq = (id: string, label: string, measuredBy: string) =>
  ({
    id: `autoeq:${id}`,
    label,
    credit: {
      maker: "AutoEq",
      measuredBy,
      link: `https://example.org/${id}`,
      viaOpra: false,
    },
    reduced: false,
  }) satisfies Version;

export const foundModel = (
  name: string,
  versions: Version[],
  choice: FoundModel["choice"] = { use: versions[0].id },
): FoundModel => ({
  model: { id: name.toLowerCase().replace(/ /g, ""), name, versions },
  choice,
  incomplete: false,
});

export async function openPanel(over: Partial<EqState> = {}) {
  let state = eqState(over);
  const store = createStore();
  store.set(receiveEqStateAtom, state);
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "eq_get_state") return state;
    if (cmd.startsWith("eq_")) sent.push([cmd, args as Args]);
    const answer = answers[cmd];
    return typeof answer === "function"
      ? (answer as (args: Args) => unknown)(args as Args)
      : (answer ?? null);
  });
  renderHook(() => useShortcuts({ playPause }));
  const view = render(
    <Provider store={store}>
      <ToastProvider>
        <main>elsewhere</main>
        <Profiler id="bar" onRender={() => void commits.count++}>
          <PlayerBar />
        </Profiler>
      </ToastProvider>
    </Provider>,
  );
  /** For a command, which runs in `act` already. The event can come later. */
  const tell = (next: Partial<EqState>, eventMs = 0) => {
    const known = (state = { ...state, ...next, rev: state.rev + 1 });
    const send = () => store.set(receiveEqStateAtom, known);
    if (eventMs) setTimeout(send, eventMs);
    else send();
  };
  const becomes = (next: Partial<EqState>) => act(async () => tell(next));
  await click(eqButton());
  return { ...view, store, becomes, tell };
}

/** As a browser does it: the focus moves unless mousedown is prevented. With
 *  `detail` 2 it is the second click of a double click. */
export const click = (el: Element, detail = 1) =>
  act(async () => {
    fireEvent.pointerDown(el, { pointerId: 1, buttons: 1 });
    if (fireEvent.mouseDown(el, { detail })) {
      const target = el.closest<HTMLElement>(
        "button, input, textarea, [tabindex]",
      );
      if (target) target.focus();
      else (document.activeElement as HTMLElement).blur();
    }
    fireEvent.pointerUp(el, { pointerId: 1 });
    fireEvent.mouseUp(el);
    fireEvent.click(el, { detail });
  });

/** Enter or Space on a button. */
export const pressKeyOn = (el: HTMLElement) =>
  act(async () => {
    el.focus();
    fireEvent.click(el, { detail: 0 });
  });

export const key = (k: string) =>
  act(
    async () =>
      void fireEvent.keyDown(document.activeElement!, {
        key: k,
        code: k === " " ? "Space" : k,
      }),
  );

export const type = (field: HTMLElement, value: string) =>
  act(async () => void fireEvent.change(field, { target: { value } }));

export const settle = (ms = 0) =>
  act(async () => void (await vi.advanceTimersByTimeAsync(ms)));

export const eqButton = () => screen.getByRole("button", { name: "Equalizer" });
export const panel = () => screen.queryByRole("dialog", { name: "Equalizer" });
export const inPanel = () => within(panel()!);
export const button = (name: string | RegExp) =>
  inPanel().getByRole("button", { name });
export const searchBox = () =>
  inPanel().getByRole("combobox", { name: "Search headphones" });
export const option = (name: string | RegExp) =>
  inPanel().getByRole("option", { name });
/** What a row is called. */
export const nameOf = (row: Element) =>
  (row.getAttribute("aria-labelledby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent)
    .join(" ");
export const options = () => inPanel().queryAllByRole("option").map(nameOf);
