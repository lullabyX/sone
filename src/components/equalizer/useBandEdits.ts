import { useEffect, useLayoutEffect, useState } from "react";
import { useStore, type createStore } from "jotai";
import { eqGetState, type Band } from "../../api/equalizer";
import {
  bandEditAtom,
  eqStateAtom,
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
  /** The point that is dragged isn't there any more. */
  onDragLost: () => void;
}

/** Where a point is on the graph. */
export type Place = Pick<Band, "freq" | "gain">;

interface Drag {
  index: number;
  /** The newest adjustments, with the last step. */
  bands: Band[];
  /** As it was before. */
  quieterDb: number | null;
  /** What the backend is going to say about our own changes, in order. */
  expected: string[];
  /** Everything the dragged adjustment was so far, to know it by. */
  seen: Set<string>;
  unwatch: () => void;
}

const same = (b: Band) => JSON.stringify([b.shape, b.freq, b.gain, b.q]);
const contentOf = (bands: Band[]) =>
  JSON.stringify(bands.map((b) => [b.shape, b.freq, b.gain, b.q]));
const moved = (bands: Band[], index: number, { freq, gain }: Place) =>
  bands.map((b, i) => (i === index ? { ...b, freq, gain } : b));

function createBandEdits(
  store: ReturnType<typeof createStore>,
  { editBands, saveOwn }: ReturnType<typeof useEqActions>,
  { output, preset: first }: Edited,
) {
  let callbacks: Callbacks | null = null;
  /** The preset being edited, and the one the editor shows. They differ from
   *  when a new one is made until its state has arrived. */
  let preset = first;
  let shown = preset;
  let waiting: Band[] | null = null;
  let sending: Band[] | null = null;
  let running: Promise<void> | null = null;
  let drag: Drag | null = null;
  let isChangingPreset = false;
  let isHurried = false;
  let stopWaiting = () => {};
  let mine: BandEdit | null = null;

  const show = (bands: Band[]) => {
    mine = { preset: shown, bands, quieterDb: drag?.quieterDb ?? null };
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
    if (waiting || drag) return;
    if (store.get(bandEditAtom) === mine) store.set(bandEditAtom, null);
    isChangingPreset = false;
    shown = preset;
    callbacks?.onSettled(preset);
  }

  /** Sends the last adjustments in the next frame. */
  async function send() {
    await nextFrame();
    const bands = waiting;
    waiting = null;
    // Something added and removed at once needs no preset.
    if (bands && (preset !== null || bands.length > 0)) {
      isChangingPreset ||= preset === null;
      drag?.expected.push(contentOf(bands));
      drag?.seen.add(same(bands[drag.index]));
      sending = bands;
      const id = await editBands(output, preset, bands);
      sending = null;
      if (id === null) {
        waiting = null;
        endDrag();
        await settle();
        return callbacks?.onReplaced();
      }
      if (id) preset = id;
    }
    if (!waiting && !drag) await settle();
  }

  /** One at a time. What was changed meanwhile comes after it. */
  const start = (work: () => Promise<void>) => {
    running ??= work().finally(() => {
      running = null;
      if (waiting) start(send);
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

  const confirmed = () =>
    store.get(eqStateAtom)?.presets.find((p) => p.id === preset)?.bands;

  /** With what isn't confirmed yet, and the last step of a drag. */
  const now = (): Band[] => {
    if (drag) return drag.bands;
    if (mine && store.get(bandEditAtom) === mine) return mine.bands;
    const presets = store.get(shownEqStateAtom)?.presets;
    return presets?.find((p) => p.id === shown)?.bands ?? [];
  };

  /** Shows the adjustments and sends them. A drag goes on with them, unless
   *  the points aren't the same any more. */
  function change(bands: Band[]) {
    if (bands.length !== drag?.bands.length) endDrag();
    else drag.bands = bands;
    waiting = bands;
    show(bands);
    start(send);
  }

  function endDrag() {
    drag?.unwatch();
    drag = null;
  }

  /** During a drag, what the backend says is mostly an earlier step. If it's
   *  something else, like an undo, the drag goes on from there, unless another
   *  adjustment has the place of the dragged one. */
  function takeOver() {
    const bands = confirmed();
    if (!drag || !bands) return;
    const known = drag.expected.indexOf(contentOf(bands));
    if (known >= 0) return void drag.expected.splice(0, known);
    const { index, bands: before } = drag;
    drag.expected.unshift(contentOf(bands));
    if (bands.length === before.length && drag.seen.has(same(bands[index])))
      return change(moved(bands, index, before[index]));
    endDrag();
    waiting = null;
    show(bands);
    start(settle);
    callbacks?.onDragLost();
  }

  return {
    /** Null once the editor is closed. */
    attach(next: Callbacks | null) {
      callbacks = next;
    },
    now,
    change,
    /** Until `endDrag`, the steps don't show, as the graph draws them itself.
     *  Gives the adjustment as it is before. */
    startDrag(index: number): Band {
      const bands = now();
      const before = [confirmed(), sending, bands].filter((b) => !!b);
      drag = {
        index,
        bands,
        quieterDb: store.get(shownEqStateAtom)?.quieterDb ?? null,
        expected: before.map(contentOf),
        seen: new Set(
          before
            .filter((b) => b.length === bands.length)
            .map((b) => same(b[index])),
        ),
        unwatch: store.sub(eqStateAtom, takeOver),
      };
      show(bands);
      return bands[index];
    },
    /** A step of the drag, for what the newest adjustments are by now. */
    drag(place: Place) {
      if (!drag) return;
      waiting = drag.bands = moved(drag.bands, drag.index, place);
      start(send);
    },
    endDrag() {
      if (!drag) return;
      const { bands } = drag;
      endDrag();
      show(bands);
      start(waiting ? send : settle);
    },
    finish,
    /** Goes on with a copy under that name. False if it can't be saved. */
    async saveAs(name: string) {
      await finish();
      let isSaved = false;
      start(async () => {
        isChangingPreset = true;
        const id = await saveOwn(output, preset, name);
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

/** Edits the adjustments of one output's preset. What was changed last is still
 *  sent after the editor closes. */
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
  useEffect(() => () => edits.attach(null), [edits]);
  return edits;
}
