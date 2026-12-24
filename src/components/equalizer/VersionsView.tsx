import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import type { OutputView, Preset, Version } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { versionDetail } from "./eqText";
import { isFocusByKeyboard } from "./focus";
import HoldButton from "./HoldButton";
import ListProblem from "./ListProblem";
import PickRow, { ListMessage, RowArea } from "./PickRow";
import { CreditLine } from "./PresetCredit";
import { usePicking } from "./usePicking";
import { useVersions } from "./useVersions";

/** Ends the trial once: when the view goes, however that happens, or when the
 *  output changes. Call the result when another version is tried. */
function useTrial(hasMoved: boolean): () => void {
  const { endTrial } = useEqActions();
  const isOnRef = useRef(false);
  const start = useCallback(() => {
    isOnRef.current = true;
  }, []);
  const end = useCallback(() => {
    if (isOnRef.current) void endTrial();
    isOnRef.current = false;
  }, [endTrial]);
  useEffect(() => {
    start();
    return end;
  }, [start, end]);
  useEffect(() => {
    if (hasMoved) end();
  }, [hasMoved, end]);
  return start;
}

const ignore = () => {};

interface VersionsViewProps {
  output: OutputView;
  /** The one in use when the view was opened. */
  preset: Preset;
  /** SONE plays on another output by now. */
  hasMoved: boolean;
  /** What "Hold for original" needs. */
  hold: { delayMs: number; disabled: boolean; isShortGap: boolean };
  onTried: (versionId: string) => void;
}

/** Other corrections for the same headphones, to compare by listening. */
export default function VersionsView({
  output,
  preset,
  hasMoved,
  hold,
  onTried,
}: VersionsViewProps) {
  const { t } = useTranslation("player");
  const { found, problem, retry } = useVersions(preset);
  const { waitingFor, pickVersion } = usePicking();
  const startTrial = useTrial(hasMoved);
  const listRef = useRef<HTMLDivElement>(null);

  const isLoaded = found !== null;
  useLayoutEffect(() => {
    if (!isLoaded) return;
    const rows = listRef.current;
    const inUse = rows?.querySelector<HTMLElement>("[aria-current]");
    inUse?.scrollIntoView?.({ block: "nearest" });
    if (!isFocusByKeyboard()) return;
    (inUse ?? rows?.querySelector<HTMLElement>("[data-row]"))?.focus();
  }, [isLoaded]);

  const tryOut = async (id: string) => {
    startTrial();
    if (await pickVersion(output.key, id, true)) onTried(id);
  };

  const { versions = [] } = found?.model ?? {};
  const recommended =
    found && "use" in found.choice && versions.length > 1
      ? found.choice.use
      : null;
  const row = ({ id, label, credit }: Version) => (
    <PickRow
      key={id}
      title={<CreditLine credit={credit} />}
      detail={versionDetail(label, credit)}
      isDetailInName
      tag={id === recommended ? t("equalizer.versions.recommended") : undefined}
      isInUse={id === output.preset}
      isWaiting={id === waitingFor}
      onPick={() => void tryOut(id)}
    />
  );
  const reduced = versions.filter((v) => v.reduced);

  return (
    <>
      <div className="shrink-0">
        <p
          title={preset.name}
          className="truncate text-[13px] leading-[18px] font-medium text-th-text-primary"
        >
          {preset.name}
        </p>
        <p className="text-[12px] leading-[18px] text-th-text-muted">
          {versions.length === 1
            ? t("equalizer.versions.only")
            : t("equalizer.versions.hint")}
        </p>
      </div>
      <RowArea isWalkable>
        {problem ? (
          <ListProblem
            message={problem.message}
            onRetry={problem.isGone ? undefined : retry}
          />
        ) : !found ? (
          <ListMessage isBusy>
            <p>{t("equalizer.choose.loading")}</p>
          </ListMessage>
        ) : (
          <div ref={listRef}>
            {versions.filter((v) => !v.reduced).map(row)}
            {reduced.length > 0 && (
              <div className="px-2.5 pt-3 pb-1 text-[11px] leading-4 text-th-text-muted">
                <p className="font-semibold">
                  {t("equalizer.versions.reduced")}
                </p>
                <p>{t("equalizer.versions.reducedHint")}</p>
              </div>
            )}
            {reduced.map(row)}
          </div>
        )}
      </RowArea>
      <div className="shrink-0 flex">
        <HoldButton output={output.key} {...hold} onHeard={ignore} />
      </div>
    </>
  );
}
