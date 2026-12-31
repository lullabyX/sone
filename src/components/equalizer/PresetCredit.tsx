import { Trans, useTranslation } from "react-i18next";
import type { Credit, Preset } from "../../api/equalizer";
import { isEdited } from "./eqText";
import { makerPage, OPRA } from "./links";
import OutLink from "./OutLink";

/** OPRA asks for the link. */
export function ViaOpra({ isPlain }: { isPlain?: boolean }) {
  const { t } = useTranslation("player");
  return (
    <Trans
      t={t}
      i18nKey="equalizer.credit.viaOpra"
      components={{ opra: isPlain ? <span /> : <OutLink href={OPRA} /> }}
    />
  );
}

interface CreditLineProps {
  credit: Credit;
  /** The preset it was made from, for one of your own. */
  basedOn?: string | null;
  /** Without links. */
  isPlain?: boolean;
}

/** Who made it, and who measured the headphones. */
export function CreditLine({ credit, basedOn, isPlain }: CreditLineProps) {
  const { t } = useTranslation("player");
  const { maker, measuredBy, viaOpra } = credit;
  const page = makerPage(maker);
  const sentence = basedOn
    ? measuredBy
      ? "equalizer.credit.basedOnMeasured"
      : "equalizer.credit.basedOnMaker"
    : measuredBy
      ? "equalizer.credit.measured"
      : "equalizer.credit.maker";

  return (
    <>
      <Trans
        t={t}
        i18nKey={sentence}
        values={{ maker, person: measuredBy, name: basedOn }}
        components={{
          maker:
            page && !isPlain ? (
              <OutLink href={page} />
            ) : (
              <span className={isPlain ? "" : "text-th-text-secondary"} />
            ),
        }}
      />
      {viaOpra && " "}
      {viaOpra && (
        <span className="text-[11px] text-th-text-muted whitespace-nowrap">
          <ViaOpra isPlain={isPlain} />
        </span>
      )}
    </>
  );
}

interface PresetCreditProps {
  preset: Preset;
  /** All in one text, which doesn't grow with the first edit. */
  isInline?: boolean;
}

/** Who made a preset. Nothing for one made from scratch. */
export default function PresetCredit({ preset, isInline }: PresetCreditProps) {
  const { t } = useTranslation("player");
  const { kind, credit } = preset;
  const basedOn = kind === "own" ? preset.basedOn : null;
  const edited = ` · ${t("equalizer.credit.edited")}`;

  if (!credit)
    return basedOn ? t("equalizer.credit.basedOn", { name: basedOn }) : null;
  return (
    <>
      <CreditLine credit={credit} basedOn={basedOn} />
      {isInline && kind === "headphones" ? (
        isEdited(preset) ? (
          edited
        ) : (
          // Keeps the place. As real text a screen reader would read it.
          <span
            data-text={edited}
            className="invisible before:content-[attr(data-text)]"
          />
        )
      ) : (
        isEdited(preset) && (
          <span className="block">{t("equalizer.credit.edited")}</span>
        )
      )}
    </>
  );
}
