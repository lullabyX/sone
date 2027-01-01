import { useEffect } from "react";
import { useAtom, useAtomValue } from "jotai";
import { eqFileProblemAtom, isFileProblemToldAtom } from "../atoms/equalizer";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";

/** Long enough for three sentences. */
const READING_MS = 15000;

/** Says once what was wrong with the equalizer's file, as soon as it matters. */
export function useEqFileProblem(matters: boolean) {
  const problem = useAtomValue(eqFileProblemAtom);
  const [isTold, setIsTold] = useAtom(isFileProblemToldAtom);
  const { showToast } = useToast();
  useEffect(() => {
    if (!problem || !matters || isTold) return;
    setIsTold(true);
    const { kind, ...details } = problem;
    showToast(
      i18n.t(`player:equalizer.fileProblem.${kind}`, details),
      "error",
      READING_MS,
    );
  }, [problem, matters, isTold, setIsTold, showToast]);
}
