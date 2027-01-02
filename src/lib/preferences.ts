import type { AppSettings, CardDensity, ThemeId } from "../types";

/** Versioned localStorage mirror read synchronously before first paint. */
export const PREFERENCES_STORAGE_KEY = "meirai-lens.preferences.v1";
export const LEGACY_SIDEBAR_KEY = "meirai-lens.sidebarExpanded";
export const LEGACY_DENSITY_KEY = "meirai-lens.density";

export const DEFAULT_THEME: ThemeId = "catppuccin-mocha";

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

function isCardDensity(value: unknown): value is CardDensity {
  return value === "small" || value === "medium" || value === "large";
}

function isThemeId(value: unknown): value is ThemeId {
  return typeof value === "string" && (THEME_IDS as readonly string[]).includes(value);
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
      },
      true,
    ),
    settings,
  );
}
