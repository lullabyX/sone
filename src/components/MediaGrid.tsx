import { ReactNode } from "react";
import { mediaGridRef } from "../lib/containerColumns";

interface MediaGridProps {
  children: ReactNode;
}

/** Responsive grid container for media cards. */
export default function MediaGrid({ children }: MediaGridProps) {
  return (
    <div className="@container" ref={mediaGridRef}>
      <div
        className="grid gap-5"
        style={{
          gridTemplateColumns:
            "repeat(var(--media-grid-cols, 1), minmax(0, 1fr))",
        }}
      >
        {children}
      </div>
    </div>
  );
}

/** Single skeleton card for the media grid. */
export function MediaCardSkeleton() {
  return (
    <div className="p-3">
      <div className="aspect-square bg-th-surface-hover rounded-md animate-pulse mb-2" />
      <div className="h-4 w-3/4 bg-th-surface-hover rounded animate-pulse mb-1" />
      <div className="h-3 w-1/2 bg-th-surface-hover rounded animate-pulse" />
    </div>
  );
}

/** Loading skeleton for the media grid. */
export function MediaGridSkeleton({ count = 18 }: { count?: number }) {
  return (
    <MediaGrid>
      {Array.from({ length: count }).map((_, i) => (
        <MediaCardSkeleton key={i} />
      ))}
    </MediaGrid>
  );
}

/** Empty state for the media grid. */
export function MediaGridEmpty({
  message = "No items found",
  hint,
}: {
  message?: string;
  hint?: string;
}) {
  return (
    <div className="text-center py-12">
      <p className="text-th-text-muted text-sm">{message}</p>
      {hint && <p className="text-th-text-faint text-xs mt-1">{hint}</p>}
    </div>
  );
}

/** Error state for the media grid. */
export function MediaGridError({ error }: { error: string }) {
  return (
    <div className="text-center py-12">
      <p className="text-th-text-muted text-sm">Failed to load content</p>
      <p className="text-th-text-faint text-xs mt-1">{error}</p>
    </div>
  );
}
