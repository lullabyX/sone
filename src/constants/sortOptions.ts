import type { ParseKeys } from "i18next";

interface SortOption {
  value: string;
  labelKey: ParseKeys<["common", "menus"]>;
  tooltipKey: ParseKeys<["common", "menus"]>;
}

const DATE_ADDED: SortOption = {
  value: "DATE",
  labelKey: "menus:sort.dateAdded",
  tooltipKey: "menus:sortedBy.dateAdded",
};
const NAME: SortOption = {
  value: "NAME",
  labelKey: "menus:sort.name",
  tooltipKey: "menus:sortedBy.name",
};

/** The first option of each list is its default. */
export const SORT_OPTIONS: Record<
  "playlists" | "albums" | "artists" | "mixes",
  SortOption[]
> = {
  playlists: [
    DATE_ADDED,
    {
      value: "DATE_UPDATED",
      labelKey: "menus:sort.lastUpdated",
      tooltipKey: "menus:sortedBy.lastUpdated",
    },
    NAME,
  ],
  albums: [
    DATE_ADDED,
    NAME,
    {
      value: "ARTIST",
      labelKey: "menus:sort.artist",
      tooltipKey: "menus:sortedBy.artist",
    },
    {
      value: "RELEASE_DATE",
      labelKey: "menus:sort.releaseDate",
      tooltipKey: "menus:sortedBy.releaseDate",
    },
  ],
  artists: [DATE_ADDED, NAME],
  mixes: [
    DATE_ADDED,
    NAME,
    {
      value: "MIX_TYPE",
      labelKey: "menus:sort.mixType",
      tooltipKey: "menus:sortedBy.mixType",
    },
  ],
};
