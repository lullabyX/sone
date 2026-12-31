import { useEffect, useId, useLayoutEffect, useRef } from "react";
import { ExternalLink, Loader2 } from "lucide-react";
import { Trans, useTranslation } from "react-i18next";
import type { Credit, OutputView, Preset, Version } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { versionDetail } from "./eqText";
import { isFocusByKeyboard } from "./focus";
import HoldButton from "./HoldButton";
import { isGeneralPage, isSheet, makerPage, openPage } from "./links";
import ListProblem from "./ListProblem";
import OutLink from "./OutLink";
import PickRow, { ListMessage, RowArea, rowButtonClass } from "./PickRow";
import { CreditLine, ViaOpra } from "./PresetCredit";
import { OpraCredit } from "./SearchCredit";
import { usePicking, usePickRows } from "./usePicking";
import { useVersions } from "./useVersions";

const ignore = () => {};

/** Who made the versions below. */
function MakerHeading({ id, credit }: { id: string; credit: Credit }) {
  const { t } = useTranslation("player");
  const { maker, viaOpra } = credit;
  const page = makerPage(maker);
  return (
    <p
      id={id}
      className="px-2.5 pt-2.5 pb-1 text-[11px] leading-4 font-semibold text-th-text-muted"
    >
      <Trans
        t={t}
        i18nKey="equalizer.versions.by"
        values={{ maker }}
        components={{ maker: page ? <OutLink href={page} /> : <span /> }}
      />
      {viaOpra && (
        <span className="font-normal">
          {" "}
          <ViaOpra />
        </span>
      )}
    </p>
  );
}

/** By maker, the one with the recommended version first. */
function byMaker(versions: Version[], recommended: string | null) {
  const groups = new Map<string, Version[]>();
  for (const version of versions) {
    const { maker } = version.credit;
    groups.set(maker, [...(groups.get(maker) ?? []), version]);
  }
  const rank = (group: Version[]) =>
    group.some((v) => v.id === recommended) ? 0 : 1;
  return [...groups.values()].sort((a, b) => rank(a) - rank(b));
}

interface VersionsViewProps {
  output: OutputView;
  /** The one in use when the view was opened. */
  preset: Preset;
  /** What "Hold for original" needs. */
  hold: {
    delayMs: number;
    isOn: boolean;
    disabled: boolean;
    isShortGap: boolean;
  };
  onTried: (versionId: string) => void;
}

/** Other corrections for the same headphones, to compare by listening. */
export default function VersionsView({
  output,
  preset,
  hold,
  onTried,
}: VersionsViewProps) {
  const { t } = useTranslation("player");
  const { endTrial } = useEqActions();
  const { found, problem, isLoading, retry } = useVersions(preset);
  const picking = usePicking();
  const id = useId();
  const listRef = useRef<HTMLDivElement>(null);

  // Only the one in use when leaving stays, whatever played in between.
  useEffect(() => () => void endTrial(), [endTrial]);

  useLayoutEffect(() => {
    if (!found) return;
    const rows = listRef.current;
    const inUse = rows?.querySelector<HTMLElement>("[aria-current]");
    inUse?.scrollIntoView?.({ block: "nearest" });
    // The button that led here has gone, or "Try again".
    const isFree = document.activeElement?.matches("body, [role=dialog]");
    if (isFree && isFocusByKeyboard())
      (inUse ?? rows?.querySelector<HTMLElement>("[data-row]"))?.focus();
  }, [found]);

  const tryOut = async (id: string) => {
    if (await picking.pickVersion(output.key, id, true)) onTried(id);
  };

  const { versions = [] } = found?.model ?? {};
  usePickRows(
    picking,
    versions.map((v) => v.id),
  );
  const recommended =
    found && "use" in found.choice && versions.length > 1
      ? found.choice.use
      : null;
  const row = ({ id, label, credit, reduced: isMixed }: Version) => {
    const { measuredBy, link } = credit;
    const detail = versionDetail(label, credit);
    // Under its maker's name it starts with what tells it apart.
    const [title, rest] = isMixed
      ? [<CreditLine credit={credit} />, detail]
      : measuredBy
        ? [t("equalizer.versions.measured", { person: measuredBy }), detail]
        : [label, null];
    const source =
      link && isSheet(link)
        ? t("equalizer.versions.sheet")
        : t("equalizer.versions.source");
    const name = (
      <>
        <CreditLine credit={credit} isPlain />
        {detail && ` ${detail}`}
      </>
    );
    return (
      <PickRow
        key={id}
        title={title}
        detail={rest}
        name={name}
        tag={
          id === recommended ? t("equalizer.versions.recommended") : undefined
        }
        isInUse={id === output.preset}
        isWaiting={id === picking.waitingFor}
        problem={picking.problemOf(id)}
        onPick={() => void tryOut(id)}
      >
        {!isMixed && link && !isGeneralPage(link) && (
          <button
            type="button"
            title={source}
            onClick={() => openPage(link)}
            className={`relative ${rowButtonClass}`}
          >
            <ExternalLink size={14} />
            <span className="sr-only">
              {source}: {name}
            </span>
          </button>
        )}
      </PickRow>
    );
  };
  const reduced = versions.filter((v) => v.reduced);
  const groups = byMaker(
    versions.filter((v) => !v.reduced),
    recommended,
  );
  const isOnly = versions.length === 1 && versions[0].id === preset.id;
  const isFromOpra = found
    ? versions.some((v) => v.credit.viaOpra)
    : !!preset.credit?.viaOpra;

  return (
    <>
      <div className="shrink-0">
        <p
          title={preset.name}
          className="truncate text-[13px] leading-[18px] font-medium text-th-text-primary"
        >
          {preset.name}
        </p>
        <p
          // Without versions it only keeps its place.
          className={`text-[12px] leading-[18px] text-th-text-muted ${found ? "" : "invisible"}`}
        >
          {found?.incomplete ? (
            <>
              {t("equalizer.versions.incomplete")}{" "}
              <button
                type="button"
                aria-disabled={isLoading}
                onClick={retry}
                className="font-semibold text-th-accent hover:underline"
              >
                {t("equalizer.choose.tryAgain")}
              </button>
              {isLoading && (
                <Loader2
                  size={12}
                  className="inline ml-1.5 align-[-2px] animate-spin"
                />
              )}
            </>
          ) : isOnly ? (
            t("equalizer.versions.only")
          ) : (
            t("equalizer.versions.hint")
          )}
        </p>
      </div>
      <RowArea isWalkable>
        {!found && problem ? (
          <ListProblem {...problem} onRetry={retry} isRetrying={isLoading} />
        ) : !found ? (
          <ListMessage isBusy>
            <p>{t("equalizer.choose.loading")}</p>
          </ListMessage>
        ) : (
          <div ref={listRef}>
            {groups.map((group, i) => {
              const { credit } = group[0];
              const headingId = `${id}-${i}`;
              return (
                <div
                  key={credit.maker}
                  role="group"
                  aria-labelledby={headingId}
                >
                  <MakerHeading id={headingId} credit={credit} />
                  {group.map(row)}
                </div>
              );
            })}
            {reduced.length > 0 && (
              <div role="group" aria-labelledby={`${id}-reduced`}>
                <div className="px-2.5 pt-3 pb-1 text-[11px] leading-4 text-th-text-muted">
                  <p id={`${id}-reduced`} className="font-semibold">
                    {t("equalizer.versions.reduced")}
                  </p>
                  <p>{t("equalizer.versions.reducedHint")}</p>
                </div>
                {reduced.map(row)}
              </div>
            )}
          </div>
        )}
      </RowArea>
      {isFromOpra && (
        <div className="shrink-0 pt-2.5 border-t border-th-border-subtle text-th-text-muted">
          <OpraCredit />
        </div>
      )}
      <div className="shrink-0 flex">
        <HoldButton output={output.key} {...hold} onHeard={ignore} />
      </div>
    </>
  );
}
