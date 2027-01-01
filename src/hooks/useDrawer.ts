import { useCallback } from "react";
import { useAtom, useAtomValue } from "jotai";
import { currentTrackIsLocalAtom } from "../atoms/playback";
import { drawerOpenAtom, drawerTabAtom } from "../atoms/ui";

export function useDrawer() {
  const [drawerOpen, setDrawerOpen] = useAtom(drawerOpenAtom);
  const [chosenTab, setChosenTab] = useAtom(drawerTabAtom);
  // A local song has only the queue; the chosen tab returns after it.
  const drawerTab = useAtomValue(currentTrackIsLocalAtom) ? "queue" : chosenTab;

  const setDrawerTab = useCallback(
    (tab: string) => {
      if (tab !== drawerTab) setChosenTab(tab);
    },
    [drawerTab, setChosenTab],
  );

  const toggleDrawer = useCallback(() => {
    setDrawerOpen((prev) => !prev);
  }, [setDrawerOpen]);

  const openDrawerToTab = useCallback(
    (tab: string) => {
      setChosenTab(tab);
      setDrawerOpen(true);
    },
    [setChosenTab, setDrawerOpen],
  );

  const toggleDrawerTab = useCallback(
    (tab: string) => {
      if (drawerOpen && drawerTab === tab) {
        setDrawerOpen(false);
      } else {
        setChosenTab(tab);
        setDrawerOpen(true);
      }
    },
    [drawerOpen, drawerTab, setDrawerOpen, setChosenTab],
  );

  return {
    drawerOpen,
    drawerTab,
    setDrawerOpen,
    setDrawerTab,
    toggleDrawer,
    openDrawerToTab,
    toggleDrawerTab,
  };
}
