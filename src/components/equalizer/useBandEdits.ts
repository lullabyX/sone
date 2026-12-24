import { useEffect, useLayoutEffect, useState } from "react";
import { useStore, type createStore } from "jotai";
import { eqGetState, type Band } from "../../api/equalizer";
import {
  bandEditAtom,
  receiveEqStateAtom,
  shownEqStateAtom,
  type BandEdit,
} from "../../atoms/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";

interface Edited {
  output: string;
  /** Null for one that starts from nothing. */
  preset: string | null;
}
interface Callbacks {
  /** The preset may be another one now, as the first adjustment makes one. */
  onSettled: (preset: string | null) => void;
  /** The output uses another preset by now, so nothing was changed. */
  onReplaced: () => void;
}

function createBandEdits(
  store: ReturnType<typeof createStore>,
  { editBands, saveOwn }: ReturnType<typeof useEqActions>,
  { output, preset: first }: Edited,
) {
  /** The preset being edited, and the one the editor shows. They differ from
   *  when a new one is made until its state has arrived. */
  let callbacks: Callbacks | null = null;
  let preset = first;
  let shown = preset;
  let waiting: Band[] | null = null;
  let running: Promise<void> | null = null;
  let isDragging = false;
  let isChangingPreset = false;
  let isHurried = false;
  let stopWaiting = () => {};
  let mine: BandEdit | null = null;

  const show = (bands: Band[], quieterDb: number | null = null) => {
    mine = { preset: shown, bands, quieterDb };
    store.set(bandEditAtom, mine);
  };

  const nextFrame = () =>
    new Promise<void>((resolve) => {
      stopWaiting = resolve;
      if (isHurried) resolve();
      else requestAnimationFrame(() => resolve());
    });

  /** Hands over to the backend's state, unless something changed again. The
   *  event can come after the answer, so the state is asked for. */
  async function settle() {
    await eqGetState(false)
      .then((state) => store.set(receiveEqStateAtom, state))
      .catch(() => {});
    if (waiting || isDragging) return;
    if (store.get(bandEditAtom) === mine) store.set(bandEditAtom, null);
    isChangingPreset = false;
    shown = preset;
    callbacks?.onSettled(preset);
  }

  /** Sends the last adjustments, once per frame and one call at a time. */
  async function run() {
    while (waiting) {
      await nextFrame();
      const bands: Band[] = waiting;
      waiting = null;
      // Something added and removed at once needs no preset.
      if (preset !== null || bands.length > 0) {
        isChangingPreset ||= preset === null;
        const id = await editBands(output, preset, bands);
        if (id === null) {
          waiting = null;
          isDragging = false;
          await settle();
          return callbacks?.onReplaced();
        }
        if (id) preset = id;
      }
      if (!waiting && !isDragging) await settle();
    }
  }

  const start = (work: () => Promise<void>) => {
    running ??= work().finally(() => {
      running = null;
      if (waiting) start(run);
    });
  };

  /** Resolves when everything was sent. */
  async function finish() {
    isHurried = true;
    while (running) {
      stopWaiting();
      await running;
    }
    isHurried = false;
  }

  /** With what isn't confirmed yet. */
  const now = (): Band[] => {
    if (mine && store.get(bandEditAtom) === mine) return mine.bands;
    const presets = store.get(shownEqStateAtom)?.presets;
    return presets?.find((p) => p.id === shown)?.bands ?? [];
  };

  return {
    /** Null once the editor is closed. */
    attach(next: Callbacks | null) {
      callbacks = next;
    },
    now,
    /** Shows the adjustments and sends them. Ends a drag. */
    change(bands: Band[]) {
      isDragging = false;
      waiting = bands;
      show(bands);
      start(run);
    },
    /** From now on nothing changes on screen, as the drag draws itself. */
    startDrag() {
      isDragging = true;
      show(now(), store.get(shownEqStateAtom)?.quieterDb);
    },
    drag(bands: Band[]) {
      waiting = bands;
      start(run);
    },
    /** For a drag that went nowhere. */
    endDrag() {
      isDragging = false;
      start(settle);
    },
    finish,
    /** Goes on with a copy under that name. False if it can't be saved. */
    async saveAs(name: string) {
      await finish();
      let isSaved = false;
      start(async () => {
        isChangingPreset = true;
        const id = await saveOwn(output, name);
        isSaved = id !== null;
        if (id !== null) preset = id;
        await settle();
      });
      await running;
      return isSaved;
    },
    /** Its preset is about to change, so another one doesn't replace it. */
    isChangingPreset: () => isChangingPreset,
  };
}

/** Edits the adjustments of one output's preset. What was changed last is also
 *  sent when the editor closes. */
export function useBandEdits({
  output,
  preset,
  ...callbacks
}: Edited & Callbacks) {
  const store = useStore();
  const actions = useEqActions();
  const [edits] = useState(() =>
    createBandEdits(store, actions, { output, preset }),
  );
  useLayoutEffect(() => edits.attach(callbacks));
  useEffect(
    () => () => {
      edits.attach(null);
      void edits.finish();
    },
    [edits],
  );
  return edits;
}
