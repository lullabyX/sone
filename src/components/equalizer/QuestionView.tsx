import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { FoundModel } from "../../api/equalizer";
import { optionName } from "./eqText";
import { isFocusByKeyboard } from "./focus";
import PickRow, { RowArea } from "./PickRow";
import { usePickRows, type Picking } from "./usePicking";

interface QuestionViewProps {
  found: FoundModel;
  picking: Picking;
  onPick: (versionId: string) => void;
}

const NOT_SURE = "not-sure";

/** Asks what only the owner can know, such as which ear pads are on. */
export default function QuestionView({
  found: { model, choice },
  picking,
  onPick,
}: QuestionViewProps) {
  const { t } = useTranslation("player");
  const listRef = useRef<HTMLDivElement>(null);
  const [clicked, setClicked] = useState<string | null>(null);
  useLayoutEffect(() => {
    if (isFocusByKeyboard())
      listRef.current?.querySelector<HTMLElement>("[data-row]")?.focus();
  }, []);
  const { options, notSure } =
    "ask" in choice ? choice.ask : { options: [], notSure: "" };
  usePickRows(picking, [...options.map(({ id }) => id), notSure]);
  if (!options.length) return null;

  // "Not sure" can stand for one of the others.
  const row = (key: string, versionId: string) => ({
    isInUse: false,
    isWaiting: picking.waitingFor === versionId && clicked === key,
    problem: clicked === key ? picking.problemOf(versionId) : null,
    onPick: () => {
      setClicked(key);
      onPick(versionId);
    },
  });

  return (
    <>
      <p className="shrink-0 text-[12px] leading-[18px] text-th-text-muted break-words">
        {t("equalizer.question.hint", { name: model.name })}
      </p>
      <RowArea isWalkable>
        <div ref={listRef}>
          {options.map(({ id, label }) => (
            <PickRow key={id} title={optionName(label)} {...row(id, id)} />
          ))}
          <PickRow
            title={t("equalizer.question.notSure")}
            detail={t("equalizer.question.notSureHint")}
            {...row(NOT_SURE, notSure)}
          />
        </div>
      </RowArea>
    </>
  );
}
