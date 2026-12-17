import { atom } from "jotai";

/** True while listening off the record — no scrobbling, no TIDAL reports */
export const privateSessionAtom = atom(false);
