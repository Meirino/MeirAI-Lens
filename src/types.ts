export type SortKey = "newest" | "oldest" | "relevance";

export interface ImageCard {
  id: number;
  filename: string;
  folder: string;
  width: number | null;
  height: number | null;
  favorite: boolean;
  spoiled: boolean;
  source: string | null;
  sizeBytes: number;
  mtimeMs: number;
}

export interface SearchResponse {
  items: ImageCard[];
  nextCursor: string | null;
  /** Exact for a plain browse; a lower bound (capped) for filtered/text searches. */
  total: number;
  totalCapped: boolean;
  tookMs: number;
}

export interface SearchRequest {
  query: string;
  sort: SortKey;
  cursor: string | null;
  limit: number;
}

export interface MetaPair {
  key: string;
  value: string;
}

export interface ImageDetail {
  id: number;
  rootId: number;
  rootPath: string;
  relPath: string;
  absPath: string;
  filename: string;
  folder: string;
  format: string;
  sizeBytes: number;
  mtimeMs: number;
  createdMs: number | null;
  indexedMs: number;
  width: number | null;
  height: number | null;
  favorite: boolean;
  spoiled: boolean;
  missing: boolean;
  metadataState: "ok" | "none" | "error" | string;
  source: string | null;
  prompt: string | null;
  negativePrompt: string | null;
  model: string | null;
  modelHash: string | null;
  vae: string | null;
  sampler: string | null;
  scheduler: string | null;
  steps: number | null;
  cfgScale: number | null;
  seed: string | null;
  clipSkip: number | null;
  generator: string;
  generatorConfidence: string;
  generatorEvidence: string;
  extras: MetaPair[];
}

export interface RawBlock {
  key: string;
  format: "json" | "xml" | "text" | string;
  text: string;
}

export interface RawMetadataResponse {
  blocks: RawBlock[];
  error: string | null;
}

export interface RootInfo {
  id: number;
  path: string;
  online: boolean;
  imageCount: number;
  indexedCount: number;
}

export interface RemovedRoot {
  id: number;
  path: string;
  removedImages: number;
}

export interface FolderVisibilityChange {
  rootId: number;
  relPath: string;
  hidden: boolean;
  changedImages: number;
}

export interface FolderTreeEntry {
  relPath: string;
  name: string;
  visibleImages: number;
  hiddenImages: number;
  directHidden: boolean;
  inheritedHidden: boolean;
  effectiveHidden: boolean;
}

export interface RootFolderTree {
  rootId: number;
  rootPath: string;
  online: boolean;
  visibleImages: number;
  hiddenImages: number;
  folders: FolderTreeEntry[];
  hiddenRules: string[];
}

export interface ScanStatus {
  running: boolean;
  phase: string;
  rootsTotal: number;
  filesSeen: number;
  filesTotal: number;
  indexed: number;
  unchanged: number;
  errors: number;
  thumbsDone: number;
  thumbsTotal: number;
  message: string;
}

export interface LibraryStatus {
  roots: RootInfo[];
  scan: ScanStatus;
  totalImages: number;
  favoriteCount: number;
  parserVersion: number;
  scanSeq: number;
  dbPath: string;
  cacheDir: string;
}

export interface SavedFilter {
  id: number;
  name: string;
  query: string;
  sort: SortKey;
  position: number;
}

export type CardDensity = "small" | "medium" | "large";
export type ViewMode = "all" | "favorites";

export type ThemeId =
  | "catppuccin-latte"
  | "catppuccin-mocha"
  | "solarized-light"
  | "solarized-dark"
  | "rose-pine-dawn"
  | "rose-pine-main"
  | "gruvbox-light"
  | "gruvbox-dark"
  | "tokyo-night-day"
  | "tokyo-night-night"
  | "github-light"
  | "github-dark"
  | "nord-snow-storm"
  | "nord-polar-night";

export type ScanProfile = "auto" | "ssd" | "hdd";

/** Typed preferences mirrored in the catalog `settings` table. */
export interface AppSettings {
  sidebarExpanded: boolean;
  cardDensity: CardDensity;
  cardCaptions: string[];
  language: string;
  theme: ThemeId;
  scanProfile: ScanProfile;
}
