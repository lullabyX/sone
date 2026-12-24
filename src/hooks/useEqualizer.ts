import { useMemo } from "react";
import { useAtomValue, useStore, type createStore } from "jotai";
import {
  eqEditBands,
  eqEndTrial,
  eqErrorText,
  eqGetState,
  eqHold,
  eqModel,
  eqPaste,
  eqPick,
  eqRemove,
  eqRename,
  eqResetTaste,
  eqResumePreset,
  eqSaveOwn,
  eqSetOn,
  eqSetTaste,
  eqToggle,
  eqUndo,
  eqUndoEdits,
  eqUpdateOwn,
  eqUsePreset,
  type Band,
  type Taste,
  type Toggled,
  type UndoToken,
} from "../api/equalizer";
import {
  dragAtom,
  eqStateAtom,
  pendingTasteAtom,
  receiveEqStateAtom,
  shownEqStateAtom,
} from "../atoms/equalizer";
import { useToast } from "../contexts/ToastContext";

type Store = ReturnType<typeof createStore>;

interface Dots {
  output: string;
  taste: Taste;
  onError: (err: unknown) => void;
  /** Goes without waiting for a frame. */
  flushed?: boolean;
}
type Change = { dots: Dots } | { run: () => Promise<void> };

/** Enough for the backend to have taken a call that runs on another thread. */
const HEAD_START_MS = 20;

/** For finding the output when the equalizer is used for the first time. */
const OUTPUT_WAIT_MS = 2000;

/** As long as an error toast stays. */
const SAME_ERROR_MS = 3000;

/**
 * Sends the changes in the order they were made, each after the answer to the
 * one before: the web view doesn't promise to deliver two calls in order.
 * Waiting dots are replaced by newer ones and go at most once per frame,
 * unless another change is waiting behind them.
 */
function createChanges(store: Store) {
  const waiting: Change[] = [];
  let busy = false;
  let dotsDue = false;
  let frame: number | null = null;
  let complainedAt = -Infinity;
  let choices = 0;
  let toggling: Promise<Toggled> | null = null;
  let search: Promise<void> | null = null;
  const told = new WeakSet<object>();

  function pump() {
    if (busy || waiting.length === 0) return;
    const [next] = waiting;
    if ("dots" in next) {
      const isLast = waiting.every((c) => "dots" in c);
      if (isLast && !dotsDue && !next.dots.flushed) return awaitFrame();
      dotsDue = false;
      if (frame !== null) cancelAnimationFrame(frame);
      frame = null;
    }
    waiting.shift();
    busy = true;
    void ("dots" in next ? sendDots(next.dots) : next.run()).finally(() => {
      busy = false;
      pump();
    });
  }

  function awaitFrame() {
    frame ??= requestAnimationFrame(() => {
      frame = null;
      dotsDue = true;
      pump();
    });
  }

  async function sendDots({ output, taste, onError }: Dots) {
    try {
      await eqSetTaste(output, taste);
    } catch (err) {
      complain(err, onError);
    }
    void settle(output, taste);
  }

  /** A drag can fail many times a second. */
  function complain(err: unknown, onError: (err: unknown) => void) {
    if (performance.now() - complainedAt < SAME_ERROR_MS) return;
    complainedAt = performance.now();
    onError(err);
  }

  /** Several can wait for the same thing, and then get the same error. */
  function tellOnce(err: unknown, onError: (err: unknown) => void) {
    if (typeof err === "object" && err !== null) {
      if (told.has(err)) return;
      told.add(err);
    }
    onError(err);
  }

  /** Hands the dots back to the backend's state, unless they moved again. The
   *  event can come after the answer, so the state is asked for. */
  async function settle(output: string, taste: Taste) {
    const isLast = () => store.get(pendingTasteAtom)[output] === taste;
    if (!isLast()) return;
    await eqGetState(false)
      .then((state) => store.set(receiveEqStateAtom, state))
      .catch(() => {});
    if (!isLast()) return;
    const { [output]: _, ...others } = store.get(pendingTasteAtom);
    store.set(pendingTasteAtom, others);
  }

  function addDots(dots: Dots) {
    // Dots don't overtake other changes, but those of two outputs are
    // independent.
    const lastOther = waiting.map((c) => "dots" in c).lastIndexOf(false);
    const same = waiting.findIndex(
      (c, i) => i > lastOther && "dots" in c && c.dots.output === dots.output,
    );
    if (same >= 0) waiting[same] = { dots };
    else waiting.push({ dots });
    if (!dotsDue) awaitFrame();
    pump();
  }

  function add<T>(call: () => Promise<T>): Promise<T> {
    return new Promise((resolve, reject) => {
      waiting.push({ run: () => call().then(resolve, reject) });
      pump();
    });
  }

  const hasOutput = () => !!store.get(eqStateAtom)?.current.key;

  function waitForOutput(): Promise<boolean> {
    return new Promise((resolve) => {
      const end = () => {
        clearTimeout(timer);
        unsubscribe();
        resolve(hasOutput());
      };
      const check = () => {
        if (hasOutput()) end();
      };
      const timer = setTimeout(end, OUTPUT_WAIT_MS);
      const unsubscribe = store.sub(eqStateAtom, check);
      check();
    });
  }

  /** Fails if there is none after a moment. Whoever asks meanwhile shares the
   *  same search. */
  function findOutput(find = waitForOutput): Promise<void> {
    search ??= find()
      .then((isFound) => {
        if (!isFound) throw { kind: "noOutput" };
      })
      .finally(() => {
        search = null;
      });
    return search;
  }

  /** The same, for someone who hasn't used the equalizer yet. */
  const startFinding = () =>
    findOutput(async () => {
      store.set(receiveEqStateAtom, await eqGetState(true));
      return waitForOutput();
    });

  /** The first use has to find the output. Null if that was going on already:
   *  only the first one switches, but all of them fail. */
  async function toggle(): Promise<Toggled | null> {
    if (toggling) return toggling.then(() => null);
    if (hasOutput()) return add(eqToggle);
    toggling = add(eqToggle)
      .catch(async (err) => {
        if (err?.kind !== "noOutput") throw err;
        await findOutput();
        return add(eqToggle);
      })
      .finally(() => {
        toggling = null;
      });
    return toggling;
  }

  return {
    toggle,
    startFinding,
    complain,
    tellOnce,
    /** How often something was chosen that can end a waiting pick. */
    choices: () => choices,
    /** Makes `act` count as such. */
    choice:
      <A extends unknown[], R>(act: (...args: A) => R) =>
      (...args: A): R => {
        choices++;
        return act(...args);
      },
    setTaste(output: string, taste: Taste, onError: (err: unknown) => void) {
      // A copy, as `settle` tells by the object whether it is still the last.
      const dots: Dots = { output, taste: [...taste], onError };
      store.set(pendingTasteAtom, (p) => ({
        ...p,
        [output]: dots.taste,
      }));
      if (store.get(dragAtom)?.key === output) store.set(dragAtom, null);
      addDots(dots);
    },
    dragTaste(output: string, taste: Taste, onError: (err: unknown) => void) {
      const shown = store.get(shownEqStateAtom);
      if (shown?.current.key === output && !store.get(dragAtom)) {
        const { current, quieterDb } = shown;
        store.set(dragAtom, { key: output, taste: current.taste, quieterDb });
      }
      addDots({ output, taste, onError });
    },
    flushTaste() {
      for (const c of waiting) if ("dots" in c) c.dots.flushed = true;
      pump();
    },
    add,
    /** Like `add`, but the changes after it don't wait for the answer. */
    start<T>(call: () => Promise<T>): Promise<T> {
      return new Promise((resolve, reject) => {
        const run = () =>
          Promise.race([
            call().then(resolve, reject),
            new Promise<void>((r) => setTimeout(r, HEAD_START_MS)),
          ]);
        waiting.push({ run });
        pump();
      });
    },
  };
}

/** One queue for everything that uses the store. */
const queues = new WeakMap<Store, ReturnType<typeof createChanges>>();
function changesOf(store: Store) {
  const changes = queues.get(store) ?? createChanges(store);
  queues.set(store, changes);
  return changes;
}

function createActions(
  changes: ReturnType<typeof createChanges>,
  onError: (err: unknown) => void,
) {
  let hasHoldFailed = false;
  const { choices, choice } = changes;
  /** `failed` stands for an error, which was shown. */
  const change = async <T, F>(call: () => Promise<T>, failed: F) => {
    try {
      return await changes.add(call);
    } catch (err) {
      onError(err);
      return failed;
    }
  };
  /** False if it failed. */
  const succeeds = (call: () => Promise<void>) =>
    change(() => call().then(() => true), false);
  /** The token for `undo`, null if it failed. */
  const undoable = (call: () => Promise<UndoToken>) => change(call, null);
  /** While the output isn't known, the controls are disabled. */
  const forOutput = async <T, F>(
    output: string,
    act: () => Promise<T>,
    failed: F,
  ) => (output === "" ? failed : act());

  return {
    /** Goes up when a pick that waits may have been replaced. */
    choices,
    /** Shows the dots at once and sends the last ones. */
    setTaste(output: string, taste: Taste) {
      if (output !== "") changes.setTaste(output, taste, onError);
    },
    /** A step of a drag: sent, but not shown, so nothing renders. `setTaste`
     *  must follow at the end. */
    dragTaste(output: string, taste: Taste) {
      if (output !== "") changes.dragTaste(output, taste, onError);
    },
    /** Sends waiting dots now, for the end of a drag. */
    flushTaste: () => changes.flushTaste(),
    resetTaste: (output: string) =>
      forOutput(output, () => undoable(() => eqResetTaste(output)), null),
    setOn: (output: string, isOn: boolean) =>
      forOutput(output, () => succeeds(() => eqSetOn(output, isOn)), false),
    /** The release is always sent, but fails quietly if holding failed. */
    async hold(output: string, isHeld: boolean) {
      if (output === "") return false;
      try {
        await changes.add(() => eqHold(output, isHeld));
        hasHoldFailed = false;
        return true;
      } catch (err) {
        if (isHeld || !hasHoldFailed) onError(err);
        hasHoldFailed = isHeld;
        return false;
      }
    },
    usePreset: choice((output: string, id: string | null) =>
      forOutput(output, () => undoable(() => eqUsePreset(output, id)), null),
    ),
    /** The one in use keeps its dots. False if it failed. */
    resumePreset: choice((output: string, id: string | null) =>
      forOutput(
        output,
        () => succeeds(() => eqResumePreset(output, id)),
        false,
      ),
    ),
    /** False if something newer was chosen meanwhile, null if it failed, which
     *  is only shown if it `isWanted` by then. It can take a download, so the
     *  changes after it don't wait for it. */
    pick: choice(
      async (
        output: string,
        versionId: string,
        trial: boolean,
        isWanted: () => boolean = () => true,
      ) => {
        if (output === "") return null;
        try {
          return await changes.start(() => eqPick(output, versionId, trial));
        } catch (err) {
          if (isWanted()) onError(err);
          return null;
        }
      },
    ),
    endTrial: () => succeeds(eqEndTrial),
    /** The error to show beside the text, or null. */
    paste: choice(async (output: string, name: string, text: string) => {
      if (output === "") return eqErrorText({ kind: "noOutput" });
      try {
        await changes.add(() => eqPaste(output, name, text));
        return null;
      } catch (err) {
        return eqErrorText(err);
      }
    }),
    /** The id of the copy, null if it failed, as it does when the output uses
     *  another one than `preset` by now. */
    saveOwn: choice((output: string, preset: string | null, name: string) =>
      forOutput(
        output,
        () => change(() => eqSaveOwn(output, preset, name), null),
        null,
      ),
    ),
    updateOwn: choice((output: string) =>
      forOutput(output, () => succeeds(() => eqUpdateOwn(output)), false),
    ),
    /** The id of the edited preset, which is a new one without `preset`. Null
     *  if the output uses another one by now, false if it failed. */
    editBands: choice(
      async (output: string, preset: string | null, bands: Band[]) => {
        if (output === "") return false;
        try {
          return await changes.add(() => eqEditBands(output, preset, bands));
        } catch (err) {
          changes.complain(err, onError);
          return false;
        }
      },
    ),
    undoEdits: choice((id: string) => undoable(() => eqUndoEdits(id))),
    rename: (id: string, name: string) => succeeds(() => eqRename(id, name)),
    remove: choice((id: string) => undoable(() => eqRemove(id))),
    /** False if it can't be undone any more. */
    undo: choice((token: UndoToken) => change(() => eqUndo(token), false)),
    /** Follows the output from now on. False if there is none after a moment,
     *  which is only shown if it `isWanted` by then. */
    async findOutput(isWanted: () => boolean) {
      try {
        await changes.startFinding();
        return true;
      } catch (err) {
        if (isWanted()) changes.tellOnce(err, onError);
        return false;
      }
    },
    /** For the output playing now. Null if an earlier one waited for the
     *  output, or if it failed, which is only shown if it `isWanted` by then. */
    async toggle(isWanted = () => true) {
      try {
        return await changes.toggle();
      } catch (err) {
        if (isWanted()) changes.tellOnce(err, onError);
        return null;
      }
    },
    /** Null if it failed, which is only shown if it `isWanted` by then. */
    async findModel(modelId: string, isWanted = () => true) {
      try {
        return await eqModel(modelId);
      } catch (err) {
        if (isWanted()) onError(err);
        return null;
      }
    },
  };
}

/** What can be done with the equalizer, without rendering when its state
 *  changes. The actions never reject and stay the same; a failure is shown as a
 *  toast. */
export function useEqActions() {
  const store = useStore();
  const { showToast } = useToast();
  return useMemo(
    () =>
      createActions(changesOf(store), (err) =>
        showToast(eqErrorText(err), "error"),
      ),
    [store, showToast],
  );
}

/** The equalizer's state and what can be done with it. */
export function useEqualizer() {
  const actions = useEqActions();
  const state = useAtomValue(shownEqStateAtom);
  return useMemo(() => ({ state, ...actions }), [state, actions]);
}
