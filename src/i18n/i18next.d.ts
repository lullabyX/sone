import "i18next";
import type { english } from "./index";

declare module "i18next" {
  interface CustomTypeOptions {
    defaultNS: "common";
    returnNull: false;
    resources: typeof english;
  }
}
