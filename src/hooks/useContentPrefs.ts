import { useMemo } from "react";
import { useAtomValue } from "jotai";
import { allowAiAtom, allowExplicitAtom, blockedAtom } from "../atoms/playback";
import type { ContentPrefs } from "../lib/contentFilter";

export function useContentPrefs(): ContentPrefs {
  const allowExplicit = useAtomValue(allowExplicitAtom);
  const allowAi = useAtomValue(allowAiAtom);
  const blocked = useAtomValue(blockedAtom);
  return useMemo(
    () => ({ allowExplicit, allowAi, blocked }),
    [allowExplicit, allowAi, blocked],
  );
}
