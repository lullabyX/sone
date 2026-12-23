import { memo } from "react";
import { Trans, useTranslation } from "react-i18next";
import { sourceLabel, type LabelledSource } from "../lib/sourceLabel";

interface PlaySourceTextProps {
  sentence: "playingFrom" | "nextUpFrom";
  source: LabelledSource;
  /** Makes the name a link. */
  onOpen?: () => void;
  nameClass?: string;
}

/** "Playing from <name>" or "Next up from <name>". */
export default memo(function PlaySourceText({
  sentence,
  source,
  onOpen,
  nameClass,
}: PlaySourceTextProps) {
  const { t } = useTranslation("player");
  return (
    <Trans
      t={t}
      i18nKey={sentence}
      values={{ name: sourceLabel(source) }}
      components={{
        name: onOpen ? (
          <button onClick={onOpen} className={nameClass} />
        ) : nameClass ? (
          <span className={nameClass} />
        ) : (
          <></>
        ),
      }}
    />
  );
});
