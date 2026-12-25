import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useSetAtom } from "jotai";
import { eqErrorText, type FoundModel } from "../../api/equalizer";
import { rememberModelAtom } from "../../atoms/equalizer";
import { useToast } from "../../contexts/ToastContext";
import { useEqActions } from "../../hooks/useEqualizer";

export type Picking = ReturnType<typeof usePicking>;

interface Click {
  /** `choices` when it was made or sent. */
  choices: number;
  /** The same was clicked again while it waited. */
  isRepeated: boolean;
}

/** Picks headphones and versions. That can take a download, so only the newest
 *  click counts: it is the one shown as waiting, and only its failure is told,
 *  in its row or, once that is gone, in a message. Another click on what is
 *  waiting gets the same answer. */
export function usePicking() {
  const { pick, findModel, choices } = useEqActions();
  const remember = useSetAtom(rememberModelAtom);
  const newestRef = useRef<Click | null>(null);
  /** The id of what was clicked. */
  const [waitingFor, setWaitingFor] = useState<string | null>(null);
  const { showToast } = useToast();
  const [failed, setFailed] = useState<{ id: string; err: unknown } | null>(
    null,
  );
  const forgetProblem = useCallback(() => setFailed(null), []);
  /** The ids on display, unless they are about to go. */
  const rowsRef = useRef<string[]>([]);
  const showRows = useCallback((ids: string[]) => {
    rowsRef.current = ids;
  }, []);

  const begin = useCallback(
    (id: string) => {
      const click: Click = { choices: choices(), isRepeated: false };
      newestRef.current = click;
      setWaitingFor(id);
      forgetProblem();
      return click;
    },
    [choices, forgetProblem],
  );
  /** For choosing something that needs no download. */
  const supersede = useCallback(() => {
    newestRef.current = null;
    setWaitingFor(null);
    forgetProblem();
  }, [forgetProblem]);
  /** False if it wasn't the newest any more. */
  const end = useCallback((click: Click) => {
    if (newestRef.current !== click) return false;
    newestRef.current = null;
    setWaitingFor(null);
    return true;
  }, []);
  const fail = useCallback(
    (click: Click, id: string, err: unknown) => {
      if (newestRef.current !== click) return;
      if (rowsRef.current.includes(id)) setFailed({ id, err });
      else showToast(eqErrorText(err), "error");
    },
    [showToast],
  );
  const canWin = useCallback(
    (click: Click) =>
      newestRef.current === click && click.choices === choices(),
    [choices],
  );

  /** True if it is used now. */
  const send = useCallback(
    async (
      click: Click,
      /** What was clicked. */
      row: string,
      output: string,
      versionId: string,
      trial: boolean,
    ): Promise<boolean> => {
      const ask = () => {
        const answer = pick(output, versionId, trial, (err) =>
          fail(click, row, err),
        );
        click.choices = choices();
        return answer;
      };
      const isUsed = await ask();
      // Something else was chosen, but the last click was on this.
      const isMeant = isUsed === false && click.isRepeated && canWin(click);
      return (isMeant ? await ask() : isUsed) === true;
    },
    [pick, choices, canWin, fail],
  );

  /** True if it is used now. */
  const pickVersion = useShared(
    begin,
    canWin,
    useCallback(
      async (
        click: Click,
        output: string,
        versionId: string,
        trial: boolean,
      ) => {
        const isUsed = await send(click, versionId, output, versionId, trial);
        return end(click) && isUsed;
      },
      [send, end],
    ),
  );

  /** "used", the model if someone has to say which version it is, or null if
   *  nothing changed. */
  const pickModel = useShared(
    begin,
    canWin,
    useCallback(
      async (
        click: Click,
        output: string,
        modelId: string,
      ): Promise<"used" | FoundModel | null> => {
        const found = await findModel(modelId, (err) =>
          fail(click, modelId, err),
        );
        if (newestRef.current !== click) return null;
        if (found) remember(found);
        const isUsed =
          found !== null &&
          "use" in found.choice &&
          (await send(click, modelId, output, found.choice.use, false));
        if (!end(click)) return null;
        if (isUsed) return "used";
        return found && "ask" in found.choice ? found : null;
      },
      [findModel, remember, send, end, fail],
    ),
  );

  return useMemo(
    () => ({
      waitingFor,
      /** Why the last click on this row came to nothing. */
      problemOf: (id: string) =>
        failed?.id === id ? eqErrorText(failed.err) : null,
      forgetProblem,
      showRows,
      pickVersion,
      pickModel,
      supersede,
    }),
    [
      waitingFor,
      failed,
      forgetProblem,
      showRows,
      pickVersion,
      pickModel,
      supersede,
    ],
  );
}

/** For a list of what can be picked, with the ids of its rows. A failure is
 *  forgotten when the list goes. */
export function usePickRows(
  { showRows, forgetProblem }: Picking,
  ids: string[],
) {
  useLayoutEffect(() => {
    showRows(ids);
    return () => showRows([]);
  });
  useEffect(() => forgetProblem, [forgetProblem]);
}

/** While the newest call can still win, the same one again shares its answer. */
function useShared<A extends [string, string, ...unknown[]], R>(
  begin: (id: string) => Click,
  canWin: (click: Click) => boolean,
  call: (click: Click, ...args: A) => Promise<R>,
): (...args: A) => Promise<R> {
  const lastRef = useRef<{ click: Click; args: A; answer: Promise<R> } | null>(
    null,
  );
  return useCallback(
    (...args: A) => {
      const last = lastRef.current;
      if (
        last &&
        canWin(last.click) &&
        last.args.every((arg, i) => arg === args[i])
      ) {
        last.click.isRepeated = true;
        return last.answer;
      }
      const click = begin(args[1]);
      const answer = call(click, ...args);
      lastRef.current = { click, args, answer };
      return answer;
    },
    [begin, canWin, call],
  );
}
