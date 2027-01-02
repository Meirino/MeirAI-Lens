import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AppSettings,
  FolderVisibilityChange,
  ImageDetail,
  LibraryStatus,
  RawMetadataResponse,
  RemovedRoot,
  RootFolderTree,
  RootInfo,
  SavedFilter,
  SearchRequest,
  SearchResponse,
  SortKey,
} from "./types";

export const api = {
  status: () => invoke<LibraryStatus>("library_status"),
  startupReady: () => invoke<boolean>("startup_ready"),
  addRoot: (path: string) => invoke<RootInfo>("add_root", { path }),
  removeRoot: (id: number) => invoke<RemovedRoot>("remove_root_cmd", { id }),
  rescan: () => invoke<boolean>("rescan"),
  search: (request: SearchRequest) => invoke<SearchResponse>("search_images", { request }),
  detail: (id: number) => invoke<ImageDetail | null>("get_image_detail_cmd", { id }),
  rawMetadata: (id: number) => invoke<RawMetadataResponse>("raw_metadata", { id }),
  setFavorite: (id: number, favorite: boolean) =>
    invoke<boolean>("set_favorite_cmd", { id, favorite }),
  setSpoiler: (id: number, spoiled: boolean) =>
    invoke<boolean>("set_spoiler_cmd", { id, spoiled }),
  setVisibleImages: (ids: number[]) => invoke<void>("set_visible_images", { ids }),
  ensureThumbnail: (id: number) => invoke<string>("ensure_thumbnail", { id }),
  ensurePreview: (id: number) => invoke<string>("ensure_preview", { id }),
  openImage: (id: number) => invoke<void>("open_image", { id }),
  revealImage: (id: number) => invoke<void>("reveal_image", { id }),
  listFilters: () => invoke<SavedFilter[]>("list_filters"),
  saveFilter: (name: string, query: string, sort: SortKey) =>
    invoke<number>("save_filter_cmd", { name, query, sort }),
  deleteFilter: (id: number) => invoke<void>("delete_filter_cmd", { id }),
  listFolderTree: () => invoke<RootFolderTree[]>("list_folder_tree_cmd"),
  hideFolder: (rootId: number, relPath: string) =>
    invoke<FolderVisibilityChange>("hide_folder_cmd", { rootId, relPath }),
  unhideFolder: (rootId: number, relPath: string) =>
    invoke<FolderVisibilityChange>("unhide_folder_cmd", { rootId, relPath }),
  unhideAllFolders: () => invoke<number>("unhide_all_folders_cmd"),
  getSettings: () => invoke<AppSettings>("get_settings_cmd"),
  saveSettings: (settings: AppSettings) =>
    invoke<AppSettings>("save_settings_cmd", { settings }),
};

/** Opens the native folder picker. Returns null when cancelled. */
export async function pickFolder(): Promise<string | null> {
  const result = await open({
    directory: true,
    multiple: false,
    title: "Add image folder",
  });
  if (typeof result === "string") return result;
  if (Array.isArray(result) && typeof result[0] === "string") return result[0];
  return null;
}

const thumbUrlCache = new Map<number, string>();
const thumbPending = new Map<number, Promise<string>>();
const previewUrlCache = new Map<number, string>();
const previewPending = new Map<number, Promise<string>>();

export function peekThumbUrl(id: number): string | null {
  return thumbUrlCache.get(id) ?? null;
}

/** Ensure a thumbnail exists and return a cache-scoped URI for <img>. */
export function ensureThumbUrl(id: number): Promise<string> {
  const cached = thumbUrlCache.get(id);
  if (cached) return Promise.resolve(cached);
  const pending = thumbPending.get(id);
  if (pending) return pending;
  const p = api
    .ensureThumbnail(id)
    .then((path) => {
      const url = convertFileSrc(path, "thumb");
      thumbUrlCache.set(id, url);
      // Keep memory bounded; cards re-request on remount, and cache hits are cheap.
      if (thumbUrlCache.size > 6000) {
        const first = thumbUrlCache.keys().next().value;
        if (first !== undefined) thumbUrlCache.delete(first);
      }
      return url;
    })
    .finally(() => thumbPending.delete(id));
  thumbPending.set(id, p);
  return p;
}

export function peekPreviewUrl(id: number): string | null {
  return previewUrlCache.get(id) ?? null;
}

/** Ensure a medium preview exists and return a preview:// URI. */
export function ensurePreviewUrl(id: number): Promise<string> {
  const cached = previewUrlCache.get(id);
  if (cached) return Promise.resolve(cached);
  const pending = previewPending.get(id);
  if (pending) return pending;
  const p = api
    .ensurePreview(id)
    .then((path) => {
      const url = convertFileSrc(path, "preview");
      previewUrlCache.set(id, url);
      if (previewUrlCache.size > 32) {
        const first = previewUrlCache.keys().next().value;
        if (first !== undefined) previewUrlCache.delete(first);
      }
      return url;
    })
    .finally(() => previewPending.delete(id));
  previewPending.set(id, p);
  return p;
}

/** Drop any cached thumbnail URLs (used after a rescan refreshes the catalog). */
export function clearImageUrlCaches(): void {
  thumbUrlCache.clear();
  previewUrlCache.clear();
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // WebView / non-secure fallback
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(ta);
      return ok;
    } catch {
      return false;
    }
  }
}
