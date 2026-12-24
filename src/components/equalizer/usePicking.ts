import { useCallback, useMemo, useRef, useState } from "react";
import { useSetAtom } from "jotai";
import type { FoundModel } from "../../api/equalizer";
import { rememberModelAtom } from "../../atoms/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";

export type Picking = ReturnType<typeof usePicking>;

interface Click {
  /** `choices` when it was made or sent. */
  choices: number;
  /** The same was clicked again while it waited. */
  isRepeated: boolean;
}

/** Picks headphones and versions. That can take a download, so only the newest
 *  click counts: it is the one shown as waiting, and only its failure is told.
 *  Another click on what is waiting gets the same answer. */
export function usePicking() {
  const { pick, findModel, choices } = useEqActions();
  const remember = useSetAtom(rememberModelAtom);
  const newestRef = useRef<Click | null>(null);
  /** The id of what was clicked. */
  const [waitingFor, setWaitingFor] = useState<string | null>(null);

  const begin = useCallback(
    (id: string) => {
      const click: Click = { choices: choices(), isRepeated: false };
      newestRef.current = click;
      setWaitingFor(id);
      return click;
    },
    [choices],
  );
  /** For choosing something that needs no download. */
  const supersede = useCallback(() => {
    newestRef.current = null;
    setWaitingFor(null);
  }, []);
  /** False if it wasn't the newest any more. */
  const end = useCallback(
    (click: Click) => {
      if (newestRef.current !== click) return false;
      supersede();
      return true;
    },
    [supersede],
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
      output: string,
      versionId: string,
      trial: boolean,
    ): Promise<boolean> => {
      const ask = () => {
        const isNewest = () => newestRef.current === click;
        const answer = pick(output, versionId, trial, isNewest);
        click.choices = choices();
        return answer;
      };
      const isUsed = await ask();
      // Something else was chosen, but the last click was on this.
      const isMeant = isUsed === false && click.isRepeated && canWin(click);
      return (isMeant ? await ask() : isUsed) === true;
    },
    [pick, choices, canWin],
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
        const isUsed = await send(click, output, versionId, trial);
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
        const isNewest = () => newestRef.current === click;
        const found = await findModel(modelId, isNewest);
        if (!isNewest()) return null;
        if (found) remember(found);
        const isUsed =
          found !== null &&
          "use" in found.choice &&
          (await send(click, output, found.choice.use, false));
        if (!end(click)) return null;
        if (isUsed) return "used";
        return found && "ask" in found.choice ? found : null;
      },
      [findModel, remember, send, end],
    ),
  );

  return useMemo(
    () => ({ waitingFor, pickVersion, pickModel, supersede }),
    [waitingFor, pickVersion, pickModel, supersede],
  );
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
