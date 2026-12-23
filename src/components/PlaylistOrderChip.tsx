/** Says whether an own playlist shows its custom order, beside the filter. */
export default function PlaylistOrderChip({
  sortLabel,
  onBackToCustom,
}: {
  sortLabel: string | null;
  onBackToCustom: () => void;
}) {
  return (
    <div className="shrink-0 text-[12px] text-th-text-muted whitespace-nowrap">
      {sortLabel === null ? (
        "Custom order · drag to rearrange"
      ) : (
        <>
          {`Sorted by ${sortLabel} · `}
          <button
            type="button"
            className="text-th-text-secondary hover:text-th-text-primary hover:underline transition-colors"
            onClick={onBackToCustom}
          >
            Back to custom order
          </button>
        </>
      )}
    </div>
  );
}
