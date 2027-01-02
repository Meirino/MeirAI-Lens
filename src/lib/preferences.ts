import type { AppSettings, CardDensity, ScanProfile, ThemeId } from "../types";

/** Versioned localStorage mirror read synchronously before first paint. */
export const PREFERENCES_STORAGE_KEY = "meirai-lens.preferences.v1";
export const LEGACY_SIDEBAR_KEY = "meirai-lens.sidebarExpanded";
export const LEGACY_DENSITY_KEY = "meirai-lens.density";

export const DEFAULT_THEME: ThemeId = "catppuccin-mocha";

export const SCAN_PROFILE_IDS: readonly ScanProfile[] = ["auto", "ssd", "hdd"];

export const THEME_IDS: readonly ThemeId[] = [
  "catppuccin-latte",
  "catppuccin-mocha",
  "solarized-light",
  "solarized-dark",
  "rose-pine-dawn",
  "rose-pine-main",
  "gruvbox-light",
  "gruvbox-dark",
  "tokyo-night-day",
  "tokyo-night-night",
  "github-light",
  "github-dark",
  "nord-snow-storm",
  "nord-polar-night",
];

export const THEME_LABELS: Record<ThemeId, string> = {
  "catppuccin-latte": "Catppuccin Latte",
  "catppuccin-mocha": "Catppuccin Mocha",
  "solarized-light": "Solarized Light",
  "solarized-dark": "Solarized Dark",
  "rose-pine-dawn": "Rosé Pine Dawn",
  "rose-pine-main": "Rosé Pine Main",
  "gruvbox-light": "Gruvbox Light",
  "gruvbox-dark": "Gruvbox Dark",
  "tokyo-night-day": "Tokyo Night Day",
  "tokyo-night-night": "Tokyo Night Night",
  "github-light": "GitHub Light",
  "github-dark": "GitHub Dark",
  "nord-snow-storm": "Nord Snow Storm",
  "nord-polar-night": "Nord Polar Night",
};

export interface ThemeOption {
  id: ThemeId;
  label: string;
  variant: string;
  mode: "light" | "dark";
  preview: {
    canvas: string;
    surface: string;
    text: string;
    interactive: string;
    accent: string;
  };
}

export interface ThemeFamily {
  id: string;
  name: string;
  options: readonly [ThemeOption, ThemeOption];
}

/** Exact reference-chart colors used for the picker previews. */
export const THEME_FAMILIES: readonly ThemeFamily[] = [
  {
    id: "catppuccin",
    name: "Catppuccin",
    options: [
      {
        id: "catppuccin-latte",
        label: "Catppuccin Latte",
        variant: "Light",
        mode: "light",
        preview: {
          canvas: "#eff1f5",
          surface: "#ccd0da",
          text: "#4c4f69",
          interactive: "#7287fd",
          accent: "#8839ef",
        },
      },
      {
        id: "catppuccin-mocha",
        label: "Catppuccin Mocha",
        variant: "Dark",
        mode: "dark",
        preview: {
          canvas: "#1e1e2e",
          surface: "#313244",
          text: "#cdd6f4",
          interactive: "#b4befe",
          accent: "#cba6f7",
        },
      },
    ],
  },
  {
    id: "solarized",
    name: "Solarized",
    options: [
      {
        id: "solarized-light",
        label: "Solarized Light",
        variant: "Light",
        mode: "light",
        preview: {
          canvas: "#fdf6e3",
          surface: "#eee8d5",
          text: "#657b83",
          interactive: "#268bd2",
          accent: "#2aa198",
        },
      },
      {
        id: "solarized-dark",
        label: "Solarized Dark",
        variant: "Dark",
        mode: "dark",
        preview: {
          canvas: "#002b36",
          surface: "#073642",
          text: "#839496",
          interactive: "#268bd2",
          accent: "#2aa198",
        },
      },
    ],
  },
  {
    id: "rose-pine",
    name: "Rosé Pine",
    options: [
      {
        id: "rose-pine-dawn",
        label: "Rosé Pine Dawn",
        variant: "Light",
        mode: "light",
        preview: {
          canvas: "#faf4ed",
          surface: "#fffaf3",
          text: "#575279",
          interactive: "#907aa9",
          accent: "#d7827e",
        },
      },
      {
        id: "rose-pine-main",
        label: "Rosé Pine Main",
        variant: "Dark",
        mode: "dark",
        preview: {
          canvas: "#191724",
          surface: "#1f1d2e",
          text: "#e0def4",
          interactive: "#c4a7e7",
          accent: "#ebbcba",
        },
      },
    ],
  },
  {
    id: "gruvbox",
    name: "Gruvbox",
    options: [
      {
        id: "gruvbox-light",
        label: "Gruvbox Light",
        variant: "Light",
        mode: "light",
        preview: {
          canvas: "#fbf1c7",
          surface: "#ebdbb2",
          text: "#3c3836",
          interactive: "#689d6a",
          accent: "#d65d0e",
        },
      },
      {
        id: "gruvbox-dark",
        label: "Gruvbox Dark",
        variant: "Dark",
        mode: "dark",
        preview: {
          canvas: "#282828",
          surface: "#3c3836",
          text: "#ebdbb2",
          interactive: "#8ec07c",
          accent: "#fe8019",
        },
      },
    ],
  },
  {
    id: "tokyo-night",
    name: "Tokyo Night",
    options: [
      {
        id: "tokyo-night-day",
        label: "Tokyo Night Day",
        variant: "Light",
        mode: "light",
        preview: {
          canvas: "#e1e2e7",
          surface: "#d0d5e3",
          text: "#3760bf",
          interactive: "#2e7de9",
          accent: "#7847bd",
        },
      },
      {
        id: "tokyo-night-night",
        label: "Tokyo Night Night",
        variant: "Dark",
        mode: "dark",
        preview: {
          canvas: "#1a1b26",
          surface: "#24283b",
          text: "#c0caf5",
          interactive: "#7aa2f7",
          accent: "#bb9af7",
        },
      },
    ],
  },
  {
    id: "github",
    name: "GitHub",
    options: [
      {
        id: "github-light",
        label: "GitHub Light",
        variant: "Light",
        mode: "light",
        preview: {
          canvas: "#ffffff",
          surface: "#f6f8fa",
          text: "#1f2328",
          interactive: "#0969da",
          accent: "#8250df",
        },
      },
      {
        id: "github-dark",
        label: "GitHub Dark",
        variant: "Dark",
        mode: "dark",
        preview: {
          canvas: "#0d1117",
          surface: "#161b22",
          text: "#e6edf3",
          interactive: "#2f81f7",
          accent: "#a371f7",
        },
      },
    ],
  },
  {
    id: "nord",
    name: "Nord",
    options: [
      {
        id: "nord-snow-storm",
        label: "Nord Snow Storm",
        variant: "Light",
        mode: "light",
        preview: {
          canvas: "#eceff4",
          surface: "#e5e9f0",
          text: "#2e3440",
          interactive: "#5e81ac",
          accent: "#88c0d0",
        },
      },
      {
        id: "nord-polar-night",
        label: "Nord Polar Night",
        variant: "Dark",
        mode: "dark",
        preview: {
          canvas: "#2e3440",
          surface: "#3b4252",
          text: "#e5e9f0",
          interactive: "#88c0d0",
          accent: "#5e81ac",
        },
      },
    ],
  },
];

export const CARD_DENSITY_OPTIONS: ReadonlyArray<{
  key: CardDensity;
  label: string;
  title: string;
  description: string;
}> = [
  { key: "small", label: "S", title: "Small cards", description: "More images per row" },
  { key: "medium", label: "M", title: "Medium cards", description: "Balanced default" },
  { key: "large", label: "L", title: "Large cards", description: "Bigger previews" },
];

export const SCAN_PROFILE_OPTIONS: ReadonlyArray<{
  key: ScanProfile;
  label: string;
  description: string;
}> = [
  { key: "auto", label: "Auto", description: "Detect HDD/SSD per folder" },
  { key: "ssd", label: "Fast SSD", description: "Use bounded parallel scan (2 workers)" },
  { key: "hdd", label: "Spinning HDD", description: "Single reader avoids seek thrash" },
];

function isCardDensity(value: unknown): value is CardDensity {
  return value === "small" || value === "medium" || value === "large";
}

function isThemeId(value: unknown): value is ThemeId {
  return typeof value === "string" && (THEME_IDS as readonly string[]).includes(value);
}

function isScanProfile(value: unknown): value is ScanProfile {
  return value === "auto" || value === "ssd" || value === "hdd";
}

function viewportSidebarDefault(): boolean {
  return typeof window !== "undefined" ? window.innerWidth >= 1100 : true;
}

export function normalizeAppSettings(
  input: Partial<AppSettings> | Record<string, unknown> | null | undefined,
  sidebarFallback = true,
): AppSettings {
  const raw = (input && typeof input === "object" ? input : {}) as Record<string, unknown>;
  const captions = Array.isArray(raw.cardCaptions)
    ? raw.cardCaptions
        .filter((value): value is string => typeof value === "string")
        .map((value) => value.trim())
        .filter(Boolean)
        .slice(0, 16)
    : [];
  const rawLanguage = typeof raw.language === "string" ? raw.language.trim() : "";
  return {
    sidebarExpanded:
      typeof raw.sidebarExpanded === "boolean" ? raw.sidebarExpanded : sidebarFallback,
    cardDensity: isCardDensity(raw.cardDensity) ? raw.cardDensity : "medium",
    cardCaptions: captions,
    language: rawLanguage && rawLanguage.length <= 16 ? rawLanguage : "en",
    theme: isThemeId(raw.theme) ? raw.theme : DEFAULT_THEME,
    scanProfile: isScanProfile(raw.scanProfile) ? raw.scanProfile : "auto",
  };
}

/** Synchronous boot read: new snapshot first, then legacy density/sidebar keys. */
export function readBootPreferences(): AppSettings {
  const sidebarFallback = viewportSidebarDefault();
  try {
    const rawSnapshot = localStorage.getItem(PREFERENCES_STORAGE_KEY);
    if (rawSnapshot) {
      const parsed: unknown = JSON.parse(rawSnapshot);
      if (parsed && typeof parsed === "object") {
        return normalizeAppSettings(
          parsed as Record<string, unknown>,
          sidebarFallback,
        );
      }
    }
    const legacy: Partial<AppSettings> = {};
    const sidebar = localStorage.getItem(LEGACY_SIDEBAR_KEY);
    if (sidebar === "true") legacy.sidebarExpanded = true;
    if (sidebar === "false") legacy.sidebarExpanded = false;
    const density = localStorage.getItem(LEGACY_DENSITY_KEY);
    if (isCardDensity(density)) legacy.cardDensity = density;
    if (Object.keys(legacy).length > 0) {
      return normalizeAppSettings(
        {
          sidebarExpanded: sidebarFallback,
          cardDensity: "medium",
          cardCaptions: [],
          language: "en",
          theme: DEFAULT_THEME,
          scanProfile: "auto",
          ...legacy,
        },
        sidebarFallback,
      );
    }
  } catch {
    /* storage unavailable/corrupt: use defaults */
  }
  return normalizeAppSettings({}, sidebarFallback);
}

/** True when a local snapshot or legacy preference key exists for migration. */
export function hasStoredPreferences(): boolean {
  try {
    if (localStorage.getItem(PREFERENCES_STORAGE_KEY)) return true;
    return (
      localStorage.getItem(LEGACY_SIDEBAR_KEY) != null ||
      localStorage.getItem(LEGACY_DENSITY_KEY) != null
    );
  } catch {
    return false;
  }
}

export function persistLocalPreferences(settings: AppSettings): void {
  try {
    localStorage.setItem(PREFERENCES_STORAGE_KEY, JSON.stringify(settings));
    localStorage.removeItem(LEGACY_SIDEBAR_KEY);
    localStorage.removeItem(LEGACY_DENSITY_KEY);
  } catch {
    /* local mirror is best-effort; backend persistence still runs */
  }
}

/** Apply the theme attribute before paint; actual palettes land in M5-02. */
export function applyThemePreference(theme: ThemeId): void {
  if (typeof document !== "undefined") {
    document.documentElement.dataset.theme = theme;
  }
}

export function settingsEqual(a: AppSettings, b: AppSettings): boolean {
  return (
    a.sidebarExpanded === b.sidebarExpanded &&
    a.cardDensity === b.cardDensity &&
    a.language === b.language &&
    a.theme === b.theme &&
    a.scanProfile === b.scanProfile &&
    a.cardCaptions.length === b.cardCaptions.length &&
    a.cardCaptions.every((value, index) => value === b.cardCaptions[index])
  );
}

/** Canonical backend defaults (sidebar expanded, medium, en, Catppuccin Mocha). */
export function isDefaultAppSettings(settings: AppSettings): boolean {
  return settingsEqual(
    normalizeAppSettings(
      {
        sidebarExpanded: true,
        cardDensity: "medium",
        cardCaptions: [],
        language: "en",
        theme: DEFAULT_THEME,
        scanProfile: "auto",
      },
      true,
    ),
    settings,
  );
}
