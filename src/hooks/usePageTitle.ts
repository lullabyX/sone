import { useAtomValue } from "jotai";
import { pagesVersionAtom } from "../atoms/language";

/** The heading of a page: `opened`, the title of what was clicked, or the
 *  page's own once the language was switched, as `opened` may be in the old
 *  one. */
export function usePageTitle(opened: string, own?: string): string {
  const languageSwitched = useAtomValue(pagesVersionAtom) > 0;
  return (languageSwitched && own) || opened;
}
