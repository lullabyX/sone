import { useTranslation } from "react-i18next";

/** Says whether an own playlist shows its custom order, beside the filter. */
export default function PlaylistOrderChip({
  sortLabel,
  onBackToCustom,
}: {
  sortLabel: string | null;
  onBackToCustom: () => void;
}) {
  const { t } = useTranslation("menus");
  return (
    <div className="shrink-0 text-[12px] text-th-text-muted whitespace-nowrap">
      {sortLabel === null ? (
        t("reorder.customOrder")
      ) : (
        <>
          {t("reorder.sortedBy", { sort: sortLabel })}
          {" · "}
          <button
            type="button"
            className="text-th-text-secondary hover:text-th-text-primary hover:underline transition-colors"
            onClick={onBackToCustom}
          >
            {t("reorder.backToCustom")}
          </button>
        </>
      )}
    </div>
  );
}
