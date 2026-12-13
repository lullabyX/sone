import { createContext, useContext, type ReactNode } from "react";

const PageScrollContext = createContext<HTMLElement | null>(null);
const PageOverlayContext = createContext<HTMLElement | null>(null);

/**
 * Publishes the one element that scrolls page content. Page roots carry
 * `overflow-y-auto` but are height-auto inside a block parent, so they never
 * scroll — a consumer that walks the DOM for an `overflow-y` ancestor finds one
 * of those instead and silently does nothing useful.
 *
 * `overlay` is a sticky last child of that element, for things that float
 * over the bottom of the page and scroll with nothing (the selection pill).
 * A sticky element inside a page root would stick to the page root, which
 * never scrolls.
 */
export function PageScrollProvider({
  element,
  overlay = null,
  children,
}: {
  element: HTMLElement | null;
  overlay?: HTMLElement | null;
  children: ReactNode;
}) {
  return (
    <PageScrollContext.Provider value={element}>
      <PageOverlayContext.Provider value={overlay}>
        {children}
      </PageOverlayContext.Provider>
    </PageScrollContext.Provider>
  );
}

/**
 * The value is `null` both when no provider sits above the consumer and until
 * the container's ref attaches after the first commit, so consumers must treat
 * the element as a dependency rather than reading it once.
 */
export function usePageScrollElement(): HTMLElement | null {
  return useContext(PageScrollContext);
}

/** The page's bottom overlay slot; null until it attaches or outside Layout. */
export function usePageOverlaySlot(): HTMLElement | null {
  return useContext(PageOverlayContext);
}
