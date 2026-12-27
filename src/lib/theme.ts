// ---------------------------------------------------------------------------
// Theme types, color derivation, and preset themes
// ---------------------------------------------------------------------------

export interface Theme {
  name: string;
  accent: string; // hex, e.g. "#A855F7"
  bgBase: string; // hex, e.g. "#130F1A"
}

/** @public */
export interface DerivedTheme {
  // Backgrounds
  bgBase: string;
  bgSurface: string;
  bgSurfaceHover: string;
  bgElevated: string;
  bgSidebar: string;
  bgOverlay: string;
  bgInset: string;
  bgInsetHover: string;
  bgButton: string;
  bgButtonHover: string;

  // Accent
  accent: string;
  accentHover: string;
  onAccent: string; // text/icon color on accent — black on dark themes, white on light

  // Text
  textPrimary: string;
  textSecondary: string;
  textMuted: string;
  textFaint: string;
  textDisabled: string;

  // Border / scrollbar
  borderSubtle: string;
  borderPopover: string;
  scrollbar: string;
  scrollbarHover: string;
  cardEdge: string;
  modalEdge: string;

  // Highlights (adaptive overlays)
  hlFaint: string;
  hlMed: string;
  hlStrong: string;

  // Slider / progress
  sliderTrack: string;
  sliderFill: string;
  sliderBorder: string;

  // Semantic (fixed)
  success: string;
  error: string;
  warning: string;
}

// ---------------------------------------------------------------------------
// HSL helpers
// ---------------------------------------------------------------------------

function hexToHsl(hex: string): [number, number, number] {
  let r = 0,
    g = 0,
    b = 0;
  const h = hex.replace("#", "");
  if (h.length === 3) {
    r = parseInt(h[0] + h[0], 16) / 255;
    g = parseInt(h[1] + h[1], 16) / 255;
    b = parseInt(h[2] + h[2], 16) / 255;
  } else {
    r = parseInt(h.substring(0, 2), 16) / 255;
    g = parseInt(h.substring(2, 4), 16) / 255;
    b = parseInt(h.substring(4, 6), 16) / 255;
  }

  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) / 2;
  let s = 0;
  let hue = 0;

  if (max !== min) {
    const d = max - min;
    s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
    switch (max) {
      case r:
        hue = ((g - b) / d + (g < b ? 6 : 0)) / 6;
        break;
      case g:
        hue = ((b - r) / d + 2) / 6;
        break;
      case b:
        hue = ((r - g) / d + 4) / 6;
        break;
    }
  }

  return [hue * 360, s * 100, l * 100];
}

function hslToHex(h: number, s: number, l: number): string {
  const sN = s / 100;
  const lN = l / 100;
  const c = (1 - Math.abs(2 * lN - 1)) * sN;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = lN - c / 2;
  let r = 0,
    g = 0,
    b = 0;

  if (h < 60) {
    r = c;
    g = x;
  } else if (h < 120) {
    r = x;
    g = c;
  } else if (h < 180) {
    g = c;
    b = x;
  } else if (h < 240) {
    g = x;
    b = c;
  } else if (h < 300) {
    r = x;
    b = c;
  } else {
    r = c;
    b = x;
  }

  const toHex = (v: number) => {
    const hex = Math.round((v + m) * 255)
      .toString(16)
      .padStart(2, "0");
    return hex;
  };

  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

/** Clamp a value between min and max */
function clamp(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v));
}

/** Shift lightness of a hex color by delta percent */
function shiftLightness(hex: string, delta: number): string {
  const [h, s, l] = hexToHsl(hex);
  return hslToHex(h, s, clamp(l + delta, 0, 100));
}

/** Scale lightness of a hex color by a factor (0-1 = darken, >1 = lighten) */
function scaleBrightness(hex: string, factor: number): string {
  const [h, s, l] = hexToHsl(hex);
  return hslToHex(h, s, clamp(l * factor, 0, 100));
}

// ---------------------------------------------------------------------------
// deriveTheme
// ---------------------------------------------------------------------------

export function deriveTheme(accent: string, bgBase: string): DerivedTheme {
  const [, , bgL] = hexToHsl(bgBase);
  const isDark = bgL < 50;

  // Background surfaces derived from bgBase via lightness shifts
  // For light themes, surfaces should be darker than base (not lighter)
  const dir = isDark ? 1 : -1;
  const bgSurface = shiftLightness(bgBase, 4 * dir);
  const bgSurfaceHover = shiftLightness(bgBase, 9 * dir);
  const bgElevated = shiftLightness(bgBase, 2.5 * dir);
  const bgSidebar = shiftLightness(bgBase, -2); // always darker than base
  const bgOverlay = shiftLightness(bgBase, -3); // always darker than base
  const bgInset = shiftLightness(bgBase, 7 * dir);
  const bgInsetHover = shiftLightness(bgBase, 11 * dir);
  const bgButton = shiftLightness(bgBase, 14 * dir);
  const bgButtonHover = shiftLightness(bgBase, 19 * dir);

  // Accent
  const accentHover = scaleBrightness(accent, 0.88);
  // Accent-button text/icon color: inverts with the theme — dark text on
  // dark themes, white text on light themes.
  const onAccent = isDark ? "#000000" : "#ffffff";

  // Text: for dark backgrounds, use light text at varying opacities
  // For light backgrounds, use dark text
  let textPrimary: string;
  let textSecondary: string;
  let textMuted: string;
  let textFaint: string;
  let textDisabled: string;

  if (isDark) {
    textPrimary = "#ffffff";
    textSecondary = "#b3b3b3";
    textMuted = "#a6a6a6";
    textFaint = "#666666";
    textDisabled = "#535353";
  } else {
    textPrimary = "#111111";
    textSecondary = "#444444";
    textMuted = "#666666";
    textFaint = "#666666";
    textDisabled = "#aaaaaa";
  }

  // Borders / scrollbar
  const borderSubtle = isDark ? "rgba(255,255,255,0.06)" : "rgba(0,0,0,0.08)";
  const borderPopover = isDark ? "rgba(255,255,255,0.10)" : "rgba(0,0,0,0.12)";
  const scrollbar = bgButton;
  const scrollbarHover = bgButtonHover;
  const cardEdge = isDark ? "rgba(0,0,0,0)" : "rgba(0,0,0,0.12)";
  const modalEdge = isDark ? borderSubtle : "rgba(0,0,0,0)";

  // Adaptive highlight overlays
  const hlFaint = isDark ? "rgba(255,255,255,0.04)" : "rgba(0,0,0,0.05)";
  const hlMed = isDark ? "rgba(255,255,255,0.08)" : "rgba(0,0,0,0.07)";
  const hlStrong = isDark ? "rgba(255,255,255,0.12)" : "rgba(0,0,0,0.10)";

  // Slider / progress
  const sliderTrack = isDark ? "rgba(255,255,255,0.15)" : "rgba(0,0,0,0.15)";
  const sliderFill = isDark ? "rgba(255,255,255,0.65)" : "rgba(0,0,0,0.45)";
  const sliderBorder = isDark ? bgElevated : "rgba(255,255,255,0.35)";

  return {
    bgBase,
    bgSurface,
    bgSurfaceHover,
    bgElevated,
    bgSidebar,
    bgOverlay,
    bgInset,
    bgInsetHover,
    bgButton,
    bgButtonHover,
    accent,
    accentHover,
    onAccent,
    textPrimary,
    textSecondary,
    textMuted,
    textFaint,
    textDisabled,
    borderSubtle,
    borderPopover,
    scrollbar,
    scrollbarHover,
    cardEdge,
    modalEdge,
    hlFaint,
    hlMed,
    hlStrong,
    sliderTrack,
    sliderFill,
    sliderBorder,
    success: "#1ed760",
    error: "#ff6666",
    warning: "#ffa726",
  };
}

// ---------------------------------------------------------------------------
// CSS variable mapping — keys used by useTheme to set on :root
// ---------------------------------------------------------------------------

export function themeToCssVars(dt: DerivedTheme): Record<string, string> {
  return {
    "--th-bg-base": dt.bgBase,
    "--th-bg-surface": dt.bgSurface,
    "--th-bg-surface-hover": dt.bgSurfaceHover,
    "--th-bg-elevated": dt.bgElevated,
    "--th-bg-sidebar": dt.bgSidebar,
    "--th-bg-overlay": dt.bgOverlay,
    "--th-bg-inset": dt.bgInset,
    "--th-bg-inset-hover": dt.bgInsetHover,
    "--th-bg-button": dt.bgButton,
    "--th-bg-button-hover": dt.bgButtonHover,
    "--th-accent": dt.accent,
    "--th-accent-hover": dt.accentHover,
    "--th-on-accent": dt.onAccent,
    "--th-text-primary": dt.textPrimary,
    "--th-text-secondary": dt.textSecondary,
    "--th-text-muted": dt.textMuted,
    "--th-text-faint": dt.textFaint,
    "--th-text-disabled": dt.textDisabled,
    "--th-border-subtle": dt.borderSubtle,
    "--th-border-popover": dt.borderPopover,
    "--th-scrollbar": dt.scrollbar,
    "--th-scrollbar-hover": dt.scrollbarHover,
    "--th-card-edge": dt.cardEdge,
    "--th-modal-edge": dt.modalEdge,
    "--th-hl-faint": dt.hlFaint,
    "--th-hl-med": dt.hlMed,
    "--th-hl-strong": dt.hlStrong,
    "--th-slider-track": dt.sliderTrack,
    "--th-slider-fill": dt.sliderFill,
    "--th-slider-border": dt.sliderBorder,
    "--th-success": dt.success,
    "--th-error": dt.error,
    "--th-warning": dt.warning,
  };
}

// ---------------------------------------------------------------------------
// Preset themes
// ---------------------------------------------------------------------------

export const PRESET_THEMES: Theme[] = [
  { name: "Midnight Cyan", accent: "#00FFFF", bgBase: "#020202" },
  { name: "Violet Night", accent: "#A855F7", bgBase: "#130F1A" },
  { name: "Cyberpunk", accent: "#FCE300", bgBase: "#18180C" },
  { name: "Forest", accent: "#22C55E", bgBase: "#0E1410" },
  { name: "Ocean", accent: "#3B82F6", bgBase: "#0E1118" },
  { name: "Sakura", accent: "#F9A8D4", bgBase: "#140F12" },
  { name: "Rose", accent: "#F43F5E", bgBase: "#140E0F" },
  { name: "Ember", accent: "#F97316", bgBase: "#151010" },
  { name: "Copper", accent: "#E8915A", bgBase: "#12100E" },
  { name: "Noir", accent: "#FFFFFF", bgBase: "#020202" },
  { name: "Daylight", accent: "#2563EB", bgBase: "#F5F3EE" },
  { name: "Snowfall", accent: "#0891B2", bgBase: "#F8FAFC" },
  { name: "Paper", accent: "#7C3AED", bgBase: "#FAF5FF" },
  { name: "Meadow", accent: "#16A34A", bgBase: "#F2F6EE" },
  { name: "Blossom", accent: "#E11D48", bgBase: "#FEF3F2" },
];

export const DEFAULT_THEME: Theme = PRESET_THEMES[0];

export const DEFAULT_LIGHT_THEME: Theme = PRESET_THEMES.find(
  (p) => p.name === "Daylight",
)!;

export function isDarkTheme(theme: Theme): boolean {
  return hexToHsl(theme.bgBase)[2] < 50;
}

/** The default before Midnight Cyan, migrated once by `bootstrapThemeFile`. */
export const LEGACY_DEFAULT_THEME: Theme = PRESET_THEMES.find(
  (p) => p.name === "Violet Night",
)!;

export interface ThemeCustom {
  accent: string;
  background: string;
}

export interface ThemeFile {
  version?: number;
  preset: string; // "custom" or an exact PRESET_THEMES name
  custom: ThemeCustom;
}

export const THEME_STORAGE_KEY = "sone.theme.v1";

/** The `"preset"` meaning "use the `custom` colors". Mirrors `CUSTOM_PRESET`
 *  in `src-tauri/src/theme_config.rs`. */
export const CUSTOM_PRESET = "custom";

const PRESET_NAMES = new Set(PRESET_THEMES.map((p) => p.name));

/** Normalize a `#RGB`/`#RrGgBb` color to uppercase `#RRGGBB` */
export function normalizeHex(input: string): string | null {
  if (typeof input !== "string") return null;
  const m = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/.exec(input.trim());
  if (!m) return null;
  let h = m[1];
  if (h.length === 3)
    h = h
      .split("")
      .map((c) => c + c)
      .join("");
  return `#${h.toUpperCase()}`;
}

export function themesEqual(a: Theme, b: Theme): boolean {
  return (
    a.accent.toUpperCase() === b.accent.toUpperCase() &&
    a.bgBase.toUpperCase() === b.bgBase.toUpperCase()
  );
}

/** Validate a parsed theme file and resolve it to a Theme */
export function resolveThemeFile(
  file: ThemeFile | null | undefined,
): Theme | null {
  // Check version and parameters presence
  if (!file || typeof file !== "object") return null;
  if (file.version !== undefined && file.version !== 1) return null;
  if (typeof file.preset !== "string") return null;
  const custom = file.custom;
  if (!custom || typeof custom !== "object") return null;
  const accent = normalizeHex(String(custom.accent));
  const bgBase = normalizeHex(String(custom.background));
  if (!accent || !bgBase) return null;

  if (file.preset === CUSTOM_PRESET) {
    return { name: "Custom", accent, bgBase };
  }
  if (!PRESET_NAMES.has(file.preset)) return null;
  const preset = PRESET_THEMES.find((p) => p.name === file.preset)!;
  return { name: preset.name, accent: preset.accent, bgBase: preset.bgBase };
}

/** Serialize a live Theme to file shape */
export function themeToFile(theme: Theme): ThemeFile {
  const accent = normalizeHex(theme.accent) ?? theme.accent.toUpperCase();
  const bgBase = normalizeHex(theme.bgBase) ?? theme.bgBase.toUpperCase();
  // Trust the theme's own name rather than matching colors back to a preset --
  // a custom theme that happens to land on a preset's colors is still custom.
  // The colors are still checked so a stale name can't mislabel edited colors.
  const isPreset = PRESET_THEMES.some(
    (p) =>
      p.name === theme.name &&
      p.accent.toUpperCase() === accent &&
      p.bgBase.toUpperCase() === bgBase,
  );
  return {
    version: 1,
    preset: isPreset ? theme.name : CUSTOM_PRESET,
    custom: { accent, background: bgBase },
  };
}

/** True when `value` is a usable Theme with parseable hex colors. */
export function isTheme(value: unknown): value is Theme {
  if (!value || typeof value !== "object") return false;
  const t = value as Partial<Theme>;
  return (
    typeof t.name === "string" &&
    typeof t.accent === "string" &&
    typeof t.bgBase === "string" &&
    normalizeHex(t.accent) !== null &&
    normalizeHex(t.bgBase) !== null
  );
}
