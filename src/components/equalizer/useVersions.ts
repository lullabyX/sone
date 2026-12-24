import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue, useSetAtom } from "jotai";
import {
  eqErrorText,
  eqLoadLists,
  eqModelOf,
  type FoundModel,
  type Preset,
} from "../../api/equalizer";
import { knownModelsAtom, rememberModelAtom } from "../../atoms/equalizer";

type Problem = "failed" | "incomplete" | "gone";

async function look(
  presetId: string,
  retry: boolean,
): Promise<FoundModel | Problem> {
  let isIncomplete = false;
  try {
    isIncomplete = (await eqLoadLists(retry)).incomplete;
    return await eqModelOf(presetId);
  } catch (err) {
    const { kind } = (err ?? {}) as { kind?: unknown };
    if (kind !== "unknownModel") return "failed";
    return isIncomplete ? "incomplete" : "gone";
  }
}

/** The headphones a preset is for, with all versions. */
export function useVersions({ id }: Preset) {
  const { t } = useTranslation("player");
  const known = useAtomValue(knownModelsAtom)[id] ?? null;
  const remember = useSetAtom(rememberModelAtom);
  const [found, setFound] = useState(known);
  const [problem, setProblem] = useState<Problem | null>(null);
  const [isLoading, setIsLoading] = useState(known === null);

  const load = useCallback(
    (retry: boolean) =>
      look(id, retry).then((result) => {
        setIsLoading(false);
        if (typeof result === "string") return setProblem(result);
        remember(result);
        setFound(result);
      }),
    [id, remember],
  );

  const isMissing = found === null;
  useEffect(() => {
    if (isMissing) void load(false);
  }, [isMissing, load]);

  const messages = {
    failed: {
      message: eqErrorText({ kind: "listsUnavailable" }),
      hint: t("equalizer.choose.offline"),
    },
    incomplete: {
      message: t("equalizer.choose.incomplete"),
      hint: t("equalizer.choose.incompleteHint"),
    },
    gone: { message: eqErrorText({ kind: "unknownModel" }), hint: null },
  };
  return {
    found,
    problem: problem && messages[problem],
    isLoading,
    retry: () => {
      if (isLoading) return;
      setIsLoading(true);
      void load(true);
    },
  };
}
