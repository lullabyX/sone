import { useCallback, useMemo, useRef, useState } from "react";
import { useSetAtom } from "jotai";
import type { FoundModel } from "../../api/equalizer";
import { rememberModelAtom } from "../../atoms/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";

export type Picking = ReturnType<typeof usePicking>;

/** Picks headphones and versions. That can take a download, so only the newest
 *  click counts: it is the one shown as waiting, and only its failure is told. */
export function usePicking() {
  const { pick, findModel } = useEqActions();
  const remember = useSetAtom(rememberModelAtom);
  const newestRef = useRef(0);
  /** The id of what was clicked. */
  const [waitingFor, setWaitingFor] = useState<string | null>(null);

  const start = useCallback((id: string | null) => {
    const number = ++newestRef.current;
    setWaitingFor(id);
    return () => newestRef.current === number;
  }, []);

  /** True if it is used now. */
  const pickVersion = useCallback(
    async (output: string, versionId: string, trial: boolean) => {
      const isNewest = start(versionId);
      const isUsed = await pick(output, versionId, trial, isNewest);
      if (!isNewest()) return false;
      setWaitingFor(null);
      return isUsed;
    },
    [start, pick],
  );

  /** "used", the model if someone has to say which version it is, or null if
   *  nothing changed. */
  const pickModel = useCallback(
    async (
      output: string,
      modelId: string,
    ): Promise<"used" | FoundModel | null> => {
      const isNewest = start(modelId);
      const found = await findModel(modelId, isNewest);
      if (!isNewest()) return null;
      if (found) remember(found);
      const isUsed =
        found !== null &&
        "use" in found.choice &&
        (await pick(output, found.choice.use, false, isNewest));
      if (!isNewest()) return null;
      setWaitingFor(null);
      if (isUsed) return "used";
      return found && "ask" in found.choice ? found : null;
    },
    [start, findModel, remember, pick],
  );

  /** For choosing something that needs no download. */
  const supersede = useCallback(() => void start(null), [start]);

  return useMemo(
    () => ({ waitingFor, pickVersion, pickModel, supersede }),
    [waitingFor, pickVersion, pickModel, supersede],
  );
}
