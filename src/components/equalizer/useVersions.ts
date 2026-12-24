import { useCallback, useEffect, useState } from "react";
import { useAtomValue, useSetAtom } from "jotai";
import {
  eqErrorText,
  eqLoadLists,
  eqModel,
  eqSearch,
  type FoundModel,
  type Preset,
} from "../../api/equalizer";
import { knownModelsAtom, rememberModelAtom } from "../../atoms/equalizer";

/** The lists have no presets by id, so the headphones are found by name. */
async function findByName(name: string): Promise<FoundModel> {
  await eqLoadLists();
  const hit = (await eqSearch(name)).find((h) => h.name === name);
  if (!hit) throw { kind: "unknownModel" };
  return eqModel(hit.id);
}

/** The headphones a preset is for, with all versions. */
export function useVersions({ id, name }: Preset) {
  const known = useAtomValue(knownModelsAtom)[id] ?? null;
  const remember = useSetAtom(rememberModelAtom);
  const [found, setFound] = useState(known);
  const [problem, setProblem] = useState<{
    message: string;
    isGone: boolean;
  } | null>(null);

  const load = useCallback(
    () =>
      findByName(name).then(
        (model) => {
          remember(model);
          setFound(model);
        },
        (err: { kind?: unknown } | null) =>
          setProblem({
            message: eqErrorText(err),
            isGone: err?.kind === "unknownModel",
          }),
      ),
    [name, remember],
  );

  const isMissing = found === null;
  useEffect(() => {
    if (isMissing) void load();
  }, [isMissing, load]);

  const retry = () => {
    setProblem(null);
    void load();
  };
  return { found, problem, retry };
}
