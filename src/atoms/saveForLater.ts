import { atom } from "jotai";

/** `null` until the startup id load succeeds. */
export const saveForLaterKeysAtom = atom<Set<string> | null>(null);
