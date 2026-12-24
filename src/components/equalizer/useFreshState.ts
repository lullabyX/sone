import { useEffect } from "react";
import { useSetAtom } from "jotai";
import { eqGetState } from "../../api/equalizer";
import { receiveEqStateAtom } from "../../atoms/equalizer";

/** Asks for the state now and whenever the window gets the focus: a paused
 *  SONE isn't told when it is moved to another output. */
export function useFreshState() {
  const receive = useSetAtom(receiveEqStateAtom);
  useEffect(() => {
    const ask = () =>
      void eqGetState(true)
        .then(receive)
        .catch(() => {});
    ask();
    window.addEventListener("focus", ask);
    return () => window.removeEventListener("focus", ask);
  }, [receive]);
}
