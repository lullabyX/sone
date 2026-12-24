import { Trans, useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { Preset } from "../../api/equalizer";

const isEdited = ({ kind, bands, original }: Preset) =>
  kind === "headphones" && JSON.stringify(bands) !== JSON.stringify(original);

/** Who made a preset. Nothing for one made from scratch. */
export default function PresetCredit({ preset }: { preset: Preset }) {
  const { t } = useTranslation("player");
  const { kind, credit, basedOn } = preset;
  const isBuiltOn = kind === "own" && basedOn !== null;

  if (!credit)
    return isBuiltOn ? t("equalizer.credit.basedOn", { name: basedOn }) : null;

  const { maker, measuredBy, link, viaOpra } = credit;
  const sentence = isBuiltOn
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
          maker: link ? (
            <button
              role="link"
              onClick={() => openUrl(link).catch(() => {})}
              className="text-th-text-secondary underline underline-offset-2 hover:text-th-text-primary"
            />
          ) : (
            <span className="text-th-text-secondary" />
          ),
        }}
      />
      {viaOpra && (
        <span className="text-[11px] whitespace-nowrap">
          {" "}
          {t("equalizer.credit.viaOpra")}
        </span>
      )}
      {isEdited(preset) && (
        <span className="block">{t("equalizer.credit.edited")}</span>
      )}
    </>
  );
}
