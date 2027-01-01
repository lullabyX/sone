import { openUrl } from "@tauri-apps/plugin-opener";

export const ORATORY = "https://www.reddit.com/r/oratory1990/";
export const AUTOEQ = "https://github.com/jaakkopasanen/AutoEq";
export const OPRA = "https://github.com/opra-project/OPRA";
export const OPRA_LICENSE = "https://creativecommons.org/licenses/by-sa/4.0/";

/** Where to learn about a maker of presets. */
export const makerPage = (maker: string): string | undefined =>
  ({ oratory1990: ORATORY, AutoEq: AUTOEQ })[maker];

/** Such a page says nothing about a single preset. */
export const isGeneralPage = (link: string) =>
  [ORATORY, AUTOEQ, OPRA].includes(link);

/** It leads to a PDF, as the links of oratory1990's presets do. */
export const isSheet = (link: string) => /\.pdf($|[?#])/i.test(link);

/** In the browser. */
export const openPage = (url: string) => void openUrl(url).catch(() => {});
