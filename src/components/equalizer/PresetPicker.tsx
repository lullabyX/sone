import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Search, X } from "lucide-react";
import type { OutputView, Preset, Taste } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { presetName, shorten } from "./eqText";
import ListProblem from "./ListProblem";
import PickRow, { ListMessage, MessageButton, RowArea } from "./PickRow";
import PresetRow from "./PresetRow";
import SearchCredit from "./SearchCredit";
import type { HeadphoneSearch } from "./useHeadphoneSearch";
import { usePickRows, type Picking } from "./usePicking";
import { useUndoToast } from "./useUndoToast";

const FLAT: Taste = [0, 0, 0, 0, 0];
/** Two or three lines of the message that quotes it. */
const MAX_QUOTED = 60;

interface PresetPickerProps {
  output: OutputView;
  presets: Preset[];
  search: HeadphoneSearch;
  picking: Picking;
  onPickModel: (modelId: string) => void;
  onPaste: () => void;
  /** Something else is in use now. */
  onDone: () => void;
}

/** Your presets, and headphones to search for. */
export default function PresetPicker({
  output,
  presets,
  search,
  picking,
  onPickModel,
  onPaste,
  onDone,
}: PresetPickerProps) {
  const { t } = useTranslation("player");
  const { usePreset: applyPreset, resumePreset } = useEqActions();
  const offerUndo = useUndoToast();
  const listId = useId();
  const boxRef = useRef<HTMLInputElement>(null);
  const { query, hits, error } = search;
  const isSearching = query.trim() !== "";
  // As delivered, oldest first: the state doesn't say when one was last used.
  const yours = presets.filter((p) => !p.trial);
  const inUse = presets.find((p) => p.id === output.preset) ?? null;

  const pickPreset = async (preset: Preset | null) => {
    picking.supersede();
    // Only one of your own brings its dots, and takes them along.
    const dots =
      preset?.kind === "own"
        ? (preset.taste ?? FLAT)
        : !preset && inUse?.kind === "own"
          ? FLAT
          : output.taste;
    const movesDots = dots.some((db, i) => db !== output.taste[i]);
    // To hear it again as it was.
    if (movesDots && preset && preset === inUse && !output.on) {
      if (await resumePreset(output.key, preset.id)) onDone();
      return;
    }
    const token = await applyPreset(output.key, preset?.id ?? null);
    if (token === null) return;
    onDone();
    if (movesDots)
      offerUndo(
        preset
          ? t("equalizer.choose.dotsSaved")
          : t("equalizer.choose.dotsCentered"),
        token,
      );
  };

  /** What Enter does in each row. */
  const picks = isSearching
    ? error === null
      ? (hits ?? []).map(
          ({ id }) =>
            () =>
              onPickModel(id),
        )
      : []
    : [null, ...yours].map((preset) => () => void pickPreset(preset));

  /** The row reached with the arrows, for as long as the text stays. */
  const [reached, setReached] = useState({ query, row: -1 });
  const first = isSearching ? 0 : -1;
  const row = reached.query === query ? Math.max(first, reached.row) : first;
  const at = Math.min(row, picks.length - 1);
  const [namingId, setNamingId] = useState<string | null>(null);
  // Such a row is a form for that long.
  const isNamed =
    !isSearching && namingId !== null && yours[at - 1]?.id === namingId;
  const active = isNamed ? -1 : at;
  const type = (text: string) => {
    search.type(text);
    picking.forgetProblem();
    // The form would come back with the presets and take the cursor.
    if (text.trim() !== "") setNamingId(null);
  };
  const optionId = (i: number) => `${listId}-${i}`;
  const option = (i: number) => ({ id: optionId(i), isActive: i === active });
  const activeId = active >= 0 ? optionId(active) : undefined;
  const listRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!isSearching)
      listRef.current
        ?.querySelector("[aria-selected=true]")
        ?.scrollIntoView?.({ block: "nearest" });
  }, [isSearching]);
  // After that, as Enter picks this one.
  useEffect(() => {
    if (activeId)
      document.getElementById(activeId)?.scrollIntoView?.({ block: "nearest" });
  }, [activeId, isSearching]);
  // Those of an older text are about to go.
  const isLasting = isSearching && error === null && search.isCurrent;
  usePickRows(picking, isLasting ? (hits ?? []).map(({ id }) => id) : []);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = at + (e.key === "ArrowDown" ? 1 : -1);
      const last = picks.length - 1;
      setReached({ query, row: Math.min(Math.max(next, first), last) });
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (!isSearching || search.isCurrent) picks[active]?.();
    }
  };

  const names = yours.map(presetName);
  const isLoading = search.isLoading && !hits?.length;
  const showsNoMatch =
    !isLoading && error === null && search.isCurrent && hits?.length === 0;
  const retry = () => {
    void search.retry();
    // The button goes away.
    boxRef.current?.focus();
  };

  return (
    <>
      <div className="shrink-0 relative">
        <Search
          size={16}
          className="absolute left-3 top-1/2 -translate-y-1/2 text-th-text-muted pointer-events-none"
        />
        <input
          ref={boxRef}
          autoFocus
          role="combobox"
          aria-label={t("equalizer.choose.search")}
          aria-expanded={picks.length > 0}
          aria-controls={listId}
          aria-activedescendant={activeId}
          aria-autocomplete="list"
          autoComplete="off"
          spellCheck={false}
          value={query}
          placeholder={t("equalizer.choose.placeholder")}
          onChange={(e) => type(e.target.value)}
          onKeyDown={onKeyDown}
          className="w-full h-9 px-9 rounded-lg bg-th-inset border border-th-border-subtle text-[13px] text-th-text-primary placeholder:text-th-text-muted outline-none focus:border-th-accent"
        />
        {query && (
          <button
            type="button"
            title={t("equalizer.choose.clear")}
            aria-label={t("equalizer.choose.clear")}
            onClick={() => {
              type("");
              boxRef.current?.focus();
            }}
            className="absolute right-1.5 top-1/2 -translate-y-1/2 p-1.5 rounded-md text-th-text-muted hover:text-th-text-primary transition-colors duration-150"
          >
            <X size={14} />
          </button>
        )}
      </div>
      <RowArea>
        {!isSearching ? (
          <>
            <div
              ref={listRef}
              id={listId}
              role="listbox"
              aria-label={t("equalizer.title")}
            >
              <PickRow
                title={t("equalizer.choose.none")}
                isInUse={!inUse}
                option={option(0)}
                onPick={() => void pickPreset(null)}
              />
              {yours.length > 0 && (
                <div role="group" aria-labelledby={`${listId}-yours`}>
                  <p
                    id={`${listId}-yours`}
                    className="px-2.5 pt-2.5 pb-1 text-[11px] leading-4 font-semibold text-th-text-muted"
                  >
                    {t("equalizer.choose.yours")}
                  </p>
                  {yours.map((preset, i) => (
                    <PresetRow
                      key={preset.id}
                      preset={preset}
                      hasNamesake={
                        names.indexOf(names[i]) !== names.lastIndexOf(names[i])
                      }
                      isInUse={preset === inUse}
                      option={option(i + 1)}
                      onPick={() => void pickPreset(preset)}
                      isNaming={preset.id === namingId}
                      onNaming={(is) =>
                        setNamingId((id) =>
                          is ? preset.id : id === preset.id ? null : id,
                        )
                      }
                    />
                  ))}
                </div>
              )}
            </div>
            {yours.length === 0 && (
              <ListMessage title={t("equalizer.choose.which")}>
                <p>{t("equalizer.choose.where")}</p>
              </ListMessage>
            )}
          </>
        ) : error !== null ? (
          <ListProblem
            message={error}
            hint={t("equalizer.choose.offline")}
            onRetry={retry}
          />
        ) : isLoading ? (
          <ListMessage isBusy>
            <p>{t("equalizer.choose.loading")}</p>
          </ListMessage>
        ) : showsNoMatch ? (
          <ListMessage
            title={
              search.isIncomplete
                ? t("equalizer.choose.incomplete")
                : t("equalizer.choose.noMatch", {
                    query: shorten(query.trim(), MAX_QUOTED),
                  })
            }
          >
            <p>
              {search.isIncomplete
                ? t("equalizer.choose.incompleteHint")
                : t("equalizer.choose.noMatchHint")}
            </p>
            <div className="mt-2 flex flex-wrap justify-center gap-2">
              {search.isIncomplete && (
                <MessageButton onClick={retry}>
                  {t("equalizer.choose.tryAgain")}
                </MessageButton>
              )}
              <MessageButton onClick={() => void pickPreset(null)}>
                {t("equalizer.choose.shapeMyself")}
              </MessageButton>
              <MessageButton onClick={onPaste}>
                {t("equalizer.paste.title")}
              </MessageButton>
            </div>
          </ListMessage>
        ) : (
          <div id={listId} role="listbox" aria-label={t("equalizer.title")}>
            {hits?.map(({ id, name, makers }, i) => (
              <PickRow
                key={id}
                title={name}
                note={makers.join(" · ")}
                isInUse={inUse?.kind === "headphones" && inUse.name === name}
                isWaiting={picking.waitingFor === id}
                problem={picking.problemOf(id)}
                option={option(i)}
                onPick={() => onPickModel(id)}
              />
            ))}
          </div>
        )}
      </RowArea>
      <SearchCredit hasPaste={!showsNoMatch} onPaste={onPaste} />
    </>
  );
}
