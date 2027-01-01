import { useEffect } from "react";
import { useSetAtom } from "jotai";
import { eqGetState } from "../../api/equalizer";
import { receiveEqStateAtom } from "../../atoms/equalizer";

/** While `isWanted`, asks for the state now and whenever the window gets the
 *  focus: a paused SONE isn't told when it is moved to another output. */
export function useFreshState(isWanted = true) {
  const receive = useSetAtom(receiveEqStateAtom);
  useEffect(() => {
    if (!isWanted) return;
    const ask = () =>
      void eqGetState(true)
        .then(receive)
        .catch(() => {});
    ask();
    window.addEventListener("focus", ask);
    return () => window.removeEventListener("focus", ask);
  }, [receive, isWanted]);
}
