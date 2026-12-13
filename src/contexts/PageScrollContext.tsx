import { createContext, useContext, type ReactNode } from "react";

const PageScrollContext = createContext<HTMLElement | null>(null);
const PageContentContext = createContext<HTMLElement | null>(null);
const PageOverlayContext = createContext<HTMLElement | null>(null);

/**
 * Publishes the one element that scrolls page content. Page roots carry
 * `overflow-y-auto` but are height-auto inside a block parent, so they never
 * scroll — a consumer that walks the DOM for an `overflow-y` ancestor finds one
 * of those instead and silently does nothing useful.
 *
 * `content` wraps the page itself (its height is the page's height).
 * `overlay` is a sticky slot after it, resting at the bottom of the viewport,
 * for things that float over the page (the selection pill). A sticky element
 * inside a page root would stick to the page root, which never scrolls.
 */
export function PageScrollProvider({
  element,
  content = null,
  overlay = null,
  children,
}: {
  element: HTMLElement | null;
  content?: HTMLElement | null;
  overlay?: HTMLElement | null;
  children: ReactNode;
}) {
  return (
    <PageScrollContext.Provider value={element}>
      <PageContentContext.Provider value={content}>
        <PageOverlayContext.Provider value={overlay}>
          {children}
        </PageOverlayContext.Provider>
      </PageContentContext.Provider>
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

/** The element wrapping the page's content; null outside Layout. */
export function usePageContentElement(): HTMLElement | null {
  return useContext(PageContentContext);
}

/** The page's bottom overlay slot; null until it attaches or outside Layout. */
export function usePageOverlaySlot(): HTMLElement | null {
  return useContext(PageOverlayContext);
}
