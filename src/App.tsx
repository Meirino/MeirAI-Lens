import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { FolderPlus, LoaderCircle, Plus, X } from "lucide-react";
import {
  api,
  clearImageUrlCaches,
  pickFolder,
} from "./api";
import type {
  AppSettings,
  ImageCard as ImageCardType,
  LibraryStatus,
  RootFolderTree,
  RootInfo,
  SavedFilter,
  SortKey,
  ViewMode,
} from "./types";
import {
  addQueryToken,
  basename,
  removeQueryToken,
  splitQueryTokens,
} from "./lib/format";
import {
  applyThemePreference,
  hasStoredPreferences,
  isDefaultAppSettings,
  normalizeAppSettings,
  persistLocalPreferences,
  readBootPreferences,
  settingsEqual,
} from "./lib/preferences";
import { Sidebar } from "./components/Sidebar";
import { RemoveRootDialog } from "./components/RemoveRootDialog";
import { SettingsDialog } from "./components/SettingsDialog";
import { TopBar } from "./components/TopBar";
import { Gallery } from "./components/Gallery";
import { DetailOverlay } from "./components/DetailOverlay";
import { QuickLook } from "./components/QuickLook";
import { BrandMark } from "./components/BrandMark";

const PAGE_SIZE = 120;

function scanSummary(status: LibraryStatus | null): string {
  const scan = status?.scan;
  if (!scan) return "";
  if (scan.phase === "thumbs") {
    return `Building thumbnails · ${scan.thumbsDone.toLocaleString("en-US")} of ${scan.thumbsTotal.toLocaleString("en-US")}`;
  }
  if (scan.phase === "scanning" || scan.phase === "starting") {
    if (scan.filesSeen === 0) return scan.message || "Preparing scan";
    const parts = [`Scanning · ${scan.filesSeen.toLocaleString("en-US")} files`];
    if (scan.indexed > 0) parts.push(`${scan.indexed.toLocaleString("en-US")} indexed`);
    return parts.join(" · ");
  }
  return scan.message || "";
}

export default function App() {
  const [status, setStatus] = useState<LibraryStatus | null>(null);
  const [preferences, setPreferences] = useState<AppSettings>(readBootPreferences);
  const sidebarExpanded = preferences.sidebarExpanded;
  const density = preferences.cardDensity;
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [folderTree, setFolderTree] = useState<RootFolderTree[] | null>(null);
  const [folderTreeLoading, setFolderTreeLoading] = useState(false);
  const [folderTreeError, setFolderTreeError] = useState<string | null>(null);
  const [folderBusyKey, setFolderBusyKey] = useState<string | null>(null);
  const [revealedSpoilerIds, setRevealedSpoilerIds] = useState<Set<number>>(() => new Set());
  const [view, setView] = useState<ViewMode>("all");
  const [queryInput, setQueryInput] = useState("");
  const [appliedQuery, setAppliedQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("newest");
  const [items, setItems] = useState<ImageCardType[]>([]);
  const [total, setTotal] = useState(0);
  const [totalCapped, setTotalCapped] = useState(false);
  const [cursor, setCursor] = useState<string | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [dataVersion, setDataVersion] = useState(0);
  const [filters, setFilters] = useState<SavedFilter[]>([]);
  const [savingFilter, setSavingFilter] = useState(false);
  const [filterName, setFilterName] = useState("");
  const [detailId, setDetailId] = useState<number | null>(null);
  const [quickId, setQuickId] = useState<number | null>(null);
  const [adding, setAdding] = useState(false);
  const [removingRoot, setRemovingRoot] = useState<RootInfo | null>(null);
  const [removing, setRemoving] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const [focusTick, setFocusTick] = useState(0);
  const [toast, setToast] = useState<{ message: string; kind: "ok" | "error" } | null>(null);

  const statusRef = useRef<LibraryStatus | null>(null);
  const startupReadyRef = useRef(false);
  const lastReloadRef = useRef({ time: 0, indexed: -1 });
  const loadSeqRef = useRef(0);
  const toastTimerRef = useRef(0);
  const filterInputRef = useRef<HTMLInputElement | null>(null);
  const pendingFavoritesRefreshRef = useRef(false);
  const pendingListRefreshRef = useRef(false);
  const overlayIdsRef = useRef({ detailId: null as number | null, quickId: null as number | null });
  overlayIdsRef.current = { detailId, quickId };
  const visibleGalleryIdsRef = useRef<number[]>([]);
  const syncVisibleImages = useCallback((ids: number[]) => {
    visibleGalleryIdsRef.current = ids;
    const protectedIds = new Set(ids);
    if (overlayIdsRef.current.detailId != null) protectedIds.add(overlayIdsRef.current.detailId);
    if (overlayIdsRef.current.quickId != null) protectedIds.add(overlayIdsRef.current.quickId);
    void api.setVisibleImages(Array.from(protectedIds)).catch(() => {
      /* non-fatal: pruning protection is best-effort */
    });
  }, []);

  useEffect(() => {
    syncVisibleImages(visibleGalleryIdsRef.current);
  }, [detailId, quickId, syncVisibleImages]);

  const notify = useCallback((message: string, kind: "ok" | "error" = "ok") => {
    setToast({ message, kind });
    window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToast(null), 2200);
  }, []);

  const notifyRef = useRef(notify);
  notifyRef.current = notify;

  useEffect(() => {
    return () => window.clearTimeout(toastTimerRef.current);
  }, []);

  // -----------------------------------------------------------------------
  // Typed preferences: local boot mirror + serialized backend auto-save
  // -----------------------------------------------------------------------
  const preferencesRef = useRef(preferences);
  preferencesRef.current = preferences;
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());

  const enqueueSettingsSave = useCallback((next: AppSettings) => {
    saveQueueRef.current = saveQueueRef.current
      .catch(() => {
        /* earlier failure must not block later auto-saves */
      })
      .then(async () => {
        await api.saveSettings(next);
      })
      .catch((e) => {
        notifyRef.current(`Could not save settings: ${String(e)}`, "error");
      });
  }, []);

  const persistPreferences = useCallback(
    (nextSettings: AppSettings) => {
      const next = normalizeAppSettings(nextSettings, preferencesRef.current.sidebarExpanded);
      preferencesRef.current = next;
      setPreferences(next);
      persistLocalPreferences(next);
      applyThemePreference(next.theme);
      enqueueSettingsSave(next);
    },
    [enqueueSettingsSave],
  );

  const updatePreferences = useCallback(
    (patch: Partial<AppSettings>) => {
      persistPreferences({ ...preferencesRef.current, ...patch });
    },
    [persistPreferences],
  );

  // Reconcile the local boot mirror with the canonical catalog settings.
  // Legacy local density/sidebar keys are migrated to the typed store; a
  // cleared local mirror adopts non-default catalog settings.
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const server = normalizeAppSettings(await api.getSettings(), true);
        if (cancelled) return;
        const local = preferencesRef.current;
        if (hasStoredPreferences()) {
          persistLocalPreferences(local);
          if (!settingsEqual(server, local)) enqueueSettingsSave(local);
        } else if (isDefaultAppSettings(server)) {
          persistLocalPreferences(local);
          enqueueSettingsSave(local);
        } else {
          preferencesRef.current = server;
          setPreferences(server);
          persistLocalPreferences(server);
          applyThemePreference(server.theme);
        }
      } catch {
        /* keep local mirror when backend is unavailable */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [enqueueSettingsSave]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === ",") {
        e.preventDefault();
        setSettingsOpen(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Folder visibility tree is fetched only while Settings is open (no polling).
  const reloadFolderTree = useCallback(async () => {
    setFolderTreeLoading(true);
    try {
      const tree = await api.listFolderTree();
      setFolderTree(tree);
      setFolderTreeError(null);
    } catch (e) {
      setFolderTreeError(String(e));
    } finally {
      setFolderTreeLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!settingsOpen) return;
    void reloadFolderTree();
  }, [settingsOpen, status?.scanSeq, status?.roots?.length, reloadFolderTree]);

  // -----------------------------------------------------------------------
  // Status polling + scan-driven refreshes
  // -----------------------------------------------------------------------
  const refreshStatusNow = useCallback(async () => {
    try {
      const s = await api.status();
      const prev = statusRef.current;
      const now = Date.now();
      const scanStarted = !!prev && !prev.scan.running && s.scan.running;
      if (scanStarted) {
        lastReloadRef.current = { time: now, indexed: -1 };
      }
      const finished = !!prev && prev.scan.running && !s.scan.running;
      const countChanged = !!prev && prev.totalImages !== s.totalImages;
      // Monotonic completed-scan sequence: detects even a very fast
      // watcher-triggered scan that begins and ends between 700 ms polls.
      const scanCompleted = !!prev && s.scanSeq !== prev.scanSeq;
      const progress =
        s.scan.running &&
        s.scan.indexed >= lastReloadRef.current.indexed + 300 &&
        now - lastReloadRef.current.time > 1500;
      const firstLoad = prev == null && s.totalImages > 0;
      if (finished || scanCompleted || (countChanged && !s.scan.running) || progress || firstLoad) {
        lastReloadRef.current = { time: now, indexed: s.scan.indexed };
        if (finished || scanCompleted) clearImageUrlCaches();
        // Do not swap the result list out from under an open detail/quick-look
        // view; refresh as soon as the overlay closes instead.
        if (overlayIdsRef.current.detailId != null || overlayIdsRef.current.quickId != null) {
          pendingListRefreshRef.current = true;
        } else {
          setDataVersion((v) => v + 1);
        }
      }
      statusRef.current = s;
      setStatus(s);
    } catch {
      /* keep the previous status on transient IPC failures */
    }
  }, []);

  useEffect(() => {
    const ACTIVE_MS = 700;
    const IDLE_MS = 1500;
    let cancelled = false;
    let timer = 0;
    const schedule = () => {
      if (cancelled) return;
      const delay = statusRef.current?.scan.running ? ACTIVE_MS : IDLE_MS;
      timer = window.setTimeout(async () => {
        await refreshStatusNow();
        schedule();
      }, delay);
    };
    void refreshStatusNow().finally(schedule);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [refreshStatusNow]);

  const reloadFilters = useCallback(async () => {
    try {
      setFilters(await api.listFilters());
    } catch {
      /* non-fatal */
    }
  }, []);

  useEffect(() => {
    void reloadFilters();
  }, [reloadFilters]);

  // -----------------------------------------------------------------------
  // Query state + search loading
  // -----------------------------------------------------------------------
  const effectiveQuery = useMemo(() => {
    const q = appliedQuery.trim();
    if (view === "favorites") return q ? `is:favorite ${q}` : "is:favorite";
    return q;
  }, [view, appliedQuery]);

  const queryKey = `${view}|${effectiveQuery}|${sort}`;
  const queryKeyRef = useRef(queryKey);
  queryKeyRef.current = queryKey;

  // Debounced search-as-you-type. Filter syntax is applied by the engine; a
  // half-typed field simply shows an inline error until it becomes valid.
  useEffect(() => {
    const next = queryInput.trim();
    if (next === appliedQuery) return;
    const id = window.setTimeout(() => {
      setAppliedQuery(next);
    }, 260);
    return () => window.clearTimeout(id);
  }, [queryInput, appliedQuery]);

  const loadFirstPage = useCallback(async () => {
    const seq = ++loadSeqRef.current;
    setLoading(true);
    setLoadingMore(false);
    setSearchError(null);
    try {
      const resp = await api.search({
        query: effectiveQuery,
        sort,
        cursor: null,
        limit: PAGE_SIZE,
      });
      if (seq !== loadSeqRef.current) return;
      setItems(resp.items);
      setTotal(resp.total);
      setTotalCapped(resp.totalCapped);
      setCursor(resp.nextCursor);
      setHasMore(resp.nextCursor != null);
    } catch (e) {
      if (seq !== loadSeqRef.current) return;
      setItems([]);
      setTotal(0);
      setTotalCapped(false);
      setCursor(null);
      setHasMore(false);
      setSearchError(String(e));
    } finally {
      if (seq === loadSeqRef.current) setLoading(false);
    }
  }, [effectiveQuery, sort]);

  useEffect(() => {
    void loadFirstPage();
  }, [loadFirstPage, dataVersion]);

  // M1-09 catalog-first startup: the first catalog frame is already painted
  // (loading became false and the gallery/welcome screen is on screen). Signal
  // readiness after the next animation frame so the backend can begin its
  // non-blocking background incremental scan.
  useEffect(() => {
    if (loading || startupReadyRef.current) return;
    let cancelled = false;
    const raf = window.requestAnimationFrame(() => {
      window.setTimeout(() => {
        if (cancelled || startupReadyRef.current) return;
        startupReadyRef.current = true;
        void api
          .startupReady()
          .then(() => refreshStatusNow())
          .catch(() => {
            /* scan startup is non-fatal; user can still Rescan manually */
          });
      }, 0);
    });
    return () => {
      cancelled = true;
      window.cancelAnimationFrame(raf);
    };
  }, [loading, refreshStatusNow]);

  const loadMore = useCallback(async () => {
    if (loading || loadingMore || !hasMore || !cursor) return;
    const seq = loadSeqRef.current;
    const key = queryKey;
    setLoadingMore(true);
    try {
      const resp = await api.search({
        query: effectiveQuery,
        sort,
        cursor,
        limit: PAGE_SIZE,
      });
      if (seq !== loadSeqRef.current || key !== queryKeyRef.current) return;
      setItems((prev) => {
        const seen = new Set(prev.map((c) => c.id));
        return [...prev, ...resp.items.filter((c) => !seen.has(c.id))];
      });
      setTotal(resp.total);
      setTotalCapped(resp.totalCapped);
      setCursor(resp.nextCursor);
      setHasMore(resp.nextCursor != null);
    } catch (e) {
      if (seq === loadSeqRef.current) setSearchError(String(e));
    } finally {
      if (seq === loadSeqRef.current) setLoadingMore(false);
    }
  }, [loading, loadingMore, hasMore, cursor, effectiveQuery, sort, queryKey]);

  // -----------------------------------------------------------------------
  // Overlay lookups
  // -----------------------------------------------------------------------
  const detailCard = useMemo(
    () => (detailId != null ? items.find((c) => c.id === detailId) ?? null : null),
    [detailId, items],
  );
  const detailIndex = useMemo(
    () => (detailCard ? items.findIndex((c) => c.id === detailCard.id) : -1),
    [detailCard, items],
  );
  const quickCard = useMemo(
    () => (quickId != null ? items.find((c) => c.id === quickId) ?? null : null),
    [quickId, items],
  );
  const quickIndex = useMemo(
    () => (quickCard ? items.findIndex((c) => c.id === quickCard.id) : -1),
    [quickCard, items],
  );

  // If a card was unfavorited in the Favorites view while its overlay stayed
  // open—or a scan-driven refresh arrived while an overlay was open—refresh
  // the list once both overlays are closed.
  useEffect(() => {
    if (detailId != null || quickId != null) return;
    const favoritesDirty = pendingFavoritesRefreshRef.current;
    if (favoritesDirty) {
      pendingFavoritesRefreshRef.current = false;
      void loadFirstPage();
    }
    if (pendingListRefreshRef.current) {
      pendingListRefreshRef.current = false;
      setDataVersion((v) => v + 1);
    }
  }, [detailId, quickId, loadFirstPage]);

  // -----------------------------------------------------------------------
  // Actions
  // -----------------------------------------------------------------------
  const handleReveal = useCallback((id: number) => {
    api.revealImage(id).catch((e) => notifyRef.current(String(e), "error"));
  }, []);
  const handleOpenExternal = useCallback((id: number) => {
    api.openImage(id).catch((e) => notifyRef.current(String(e), "error"));
  }, []);

  const toggleFavorite = useCallback(
    async (card: ImageCardType) => {
      const target = !card.favorite;
      const snapshot = card.favorite;
      setItems((prev) =>
        prev.map((c) => (c.id === card.id ? { ...c, favorite: target } : c)),
      );
      setStatus((prev) =>
        prev
          ? { ...prev, favoriteCount: Math.max(0, prev.favoriteCount + (target ? 1 : -1)) }
          : prev,
      );
      if (view === "favorites" && !target) {
        const overlayOpen =
          overlayIdsRef.current.detailId === card.id ||
          overlayIdsRef.current.quickId === card.id;
        if (overlayOpen) {
          pendingFavoritesRefreshRef.current = true;
        } else {
          setItems((prev) => prev.filter((c) => c.id !== card.id));
          setTotal((t) => (totalCapped ? t : Math.max(0, t - 1)));
        }
      }
      try {
        const ok = await api.setFavorite(card.id, target);
        if (!ok) throw new Error("Image is no longer in the catalog");
        void refreshStatusNow();
      } catch (e) {
        setItems((prev) =>
          prev.map((c) => (c.id === card.id ? { ...c, favorite: snapshot } : c)),
        );
        setStatus((prev) =>
          prev
            ? { ...prev, favoriteCount: Math.max(0, prev.favoriteCount + (target ? -1 : 1)) }
            : prev,
        );
        notifyRef.current(String(e), "error");
        pendingFavoritesRefreshRef.current = false;
        void loadFirstPage();
      }
    },
    [view, totalCapped, refreshStatusNow, loadFirstPage],
  );

  const handleApplyFilter = useCallback((filter: SavedFilter) => {
    setDetailId(null);
    setQuickId(null);
    setView("all");
    setAppliedQuery(filter.query);
    setQueryInput(filter.query);
    setSort(filter.sort);
  }, []);

  const handleFilterFromDetail = useCallback(
    (token: string) => {
      const next = addQueryToken(appliedQuery, token);
      setAppliedQuery(next);
      setQueryInput(next);
      setDetailId(null);
    },
    [appliedQuery],
  );

  const handleDeleteFilter = useCallback(
    async (id: number) => {
      try {
        await api.deleteFilter(id);
        await reloadFilters();
      } catch (e) {
        notifyRef.current(String(e), "error");
      }
    },
    [reloadFilters],
  );

  const handleSaveFilter = useCallback(async () => {
    const name = filterName.trim();
    if (!name || !effectiveQuery.trim()) return;
    try {
      await api.saveFilter(name, effectiveQuery, sort);
      await reloadFilters();
      setSavingFilter(false);
      setFilterName("");
      notifyRef.current(`Saved filter “${name}”`);
    } catch (e) {
      notifyRef.current(String(e), "error");
    }
  }, [filterName, effectiveQuery, sort, reloadFilters]);

  const handleAddFolder = useCallback(async () => {
    if (adding) return;
    setAdding(true);
    try {
      const path = await pickFolder();
      if (!path) return;
      await api.addRoot(path);
      setView("all");
      setAppliedQuery("");
      setQueryInput("");
      setSort("newest");
      await refreshStatusNow();
    } catch (e) {
      notifyRef.current(String(e), "error");
    } finally {
      setAdding(false);
    }
  }, [adding, refreshStatusNow]);

  const handleRescan = useCallback(() => {
    api
      .rescan()
      .then(() => refreshStatusNow())
      .catch((e) => notifyRef.current(String(e), "error"));
  }, [refreshStatusNow]);

  const handleRemoveFolderRequest = useCallback((root: RootInfo) => {
    setRemoveError(null);
    setRemovingRoot(root);
  }, []);

  const handleCancelRemoveFolder = useCallback(() => {
    if (removing) return;
    setRemovingRoot(null);
    setRemoveError(null);
  }, [removing]);

  const handleConfirmRemoveFolder = useCallback(async () => {
    if (!removingRoot || removing) return;
    const target = removingRoot;
    setRemoving(true);
    setRemoveError(null);
    try {
      const result = await api.removeRoot(target.id);
      setRemovingRoot(null);
      setDetailId(null);
      setQuickId(null);
      pendingFavoritesRefreshRef.current = false;
      pendingListRefreshRef.current = false;
      overlayIdsRef.current = { detailId: null, quickId: null };
      syncVisibleImages([]);
      clearImageUrlCaches();
      await refreshStatusNow();
      setDataVersion((v) => v + 1);
      const removedLabel = `${result.removedImages.toLocaleString("en-US")} ${
        result.removedImages === 1 ? "image" : "images"
      }`;
      notifyRef.current(`Removed ${basename(result.path)} (${removedLabel})`);
    } catch (e) {
      setRemoveError(String(e));
    } finally {
      setRemoving(false);
    }
  }, [removingRoot, removing, syncVisibleImages, refreshStatusNow]);

  const refreshAfterVisibilityChange = useCallback(async () => {
    setDetailId(null);
    setQuickId(null);
    pendingFavoritesRefreshRef.current = false;
    pendingListRefreshRef.current = false;
    overlayIdsRef.current = { detailId: null, quickId: null };
    syncVisibleImages([]);
    clearImageUrlCaches();
    await refreshStatusNow();
    setDataVersion((v) => v + 1);
    await reloadFolderTree();
  }, [syncVisibleImages, refreshStatusNow, reloadFolderTree]);

  const handleToggleFolderHidden = useCallback(
    async (rootId: number, relPath: string, hide: boolean) => {
      if (folderBusyKey) return;
      setFolderBusyKey(`${rootId}|${relPath}`);
      try {
        const change = hide
          ? await api.hideFolder(rootId, relPath)
          : await api.unhideFolder(rootId, relPath);
        await refreshAfterVisibilityChange();
        const count = change.changedImages.toLocaleString("en-US");
        notifyRef.current(
          hide
            ? `Hidden ${change.relPath} (${count} ${change.changedImages === 1 ? "image" : "images"})`
            : `Showing ${change.relPath} (${count} restored)`,
        );
      } catch (e) {
        notifyRef.current(String(e), "error");
        await reloadFolderTree();
      } finally {
        setFolderBusyKey(null);
      }
    },
    [folderBusyKey, refreshAfterVisibilityChange, reloadFolderTree],
  );

  const handleShowAllFolders = useCallback(async () => {
    if (folderBusyKey) return;
    setFolderBusyKey("*");
    try {
      const restored = await api.unhideAllFolders();
      await refreshAfterVisibilityChange();
      notifyRef.current(
        `Showing all subfolders (${restored.toLocaleString("en-US")} ${
          restored === 1 ? "image" : "images"
        } restored)`,
      );
    } catch (e) {
      notifyRef.current(String(e), "error");
      await reloadFolderTree();
    } finally {
      setFolderBusyKey(null);
    }
  }, [folderBusyKey, refreshAfterVisibilityChange, reloadFolderTree]);

  const toggleSpoiler = useCallback(async (card: ImageCardType) => {
    const target = !card.spoiled;
    const snapshot = card.spoiled;
    setItems((prev) =>
      prev.map((item) => (item.id === card.id ? { ...item, spoiled: target } : item)),
    );
    setRevealedSpoilerIds((prev) => {
      if (!prev.has(card.id)) return prev;
      const next = new Set(prev);
      next.delete(card.id);
      return next;
    });
    try {
      const ok = await api.setSpoiler(card.id, target);
      if (!ok) throw new Error("Image is no longer in the catalog");
      notifyRef.current(target ? "Image spoiled" : "Spoiler removed");
    } catch (e) {
      setItems((prev) =>
        prev.map((item) => (item.id === card.id ? { ...item, spoiled: snapshot } : item)),
      );
      notifyRef.current(String(e), "error");
    }
  }, []);

  const revealSpoiler = useCallback((id: number) => {
    setRevealedSpoilerIds((prev) => {
      if (prev.has(id)) return prev;
      const next = new Set(prev);
      next.add(id);
      return next;
    });
  }, []);

  const handleRemoveToken = useCallback(
    (token: string) => {
      if (view === "favorites" && token === "is:favorite") {
        setView("all");
        return;
      }
      const next = removeQueryToken(appliedQuery, token);
      setAppliedQuery(next);
      setQueryInput(next);
    },
    [view, appliedQuery],
  );

  const clearFilters = useCallback(() => {
    setView("all");
    setAppliedQuery("");
    setQueryInput("");
    setSavingFilter(false);
    setFilterName("");
  }, []);

  const openGallery = useCallback(() => {
    setDetailId(null);
    setQuickId(null);
    setView("all");
    setAppliedQuery("");
    setQueryInput("");
  }, []);
  const openFavorites = useCallback(() => {
    setDetailId(null);
    setQuickId(null);
    setView("favorites");
    setAppliedQuery("");
    setQueryInput("");
  }, []);

  // Active saved filter highlights only when the full query + sort match.
  const activeFilterId = useMemo(() => {
    if (effectiveQuery === "is:favorite" && view === "favorites") return null;
    const match = filters.find((f) => f.query === effectiveQuery && f.sort === sort);
    return match ? match.id : null;
  }, [filters, effectiveQuery, sort, view]);

  useEffect(() => {
    if (savingFilter) {
      filterInputRef.current?.focus();
    }
  }, [savingFilter]);

  const tokens = useMemo(() => splitQueryTokens(effectiveQuery), [effectiveQuery]);
  const scanning = !!status?.scan.running;
  const roots = status?.roots ?? [];
  const hasActiveFilters = effectiveQuery.trim().length > 0;
  const showFilterRow = tokens.length > 0 || savingFilter;

  // Close overlays if their card vanished from the current list.
  useEffect(() => {
    if (detailId != null && !detailCard) setDetailId(null);
  }, [detailId, detailCard]);
  useEffect(() => {
    if (quickId != null && !quickCard) setQuickId(null);
  }, [quickId, quickCard]);

  const openDetailFromQuick = useCallback((id: number) => {
    setQuickId(null);
    setDetailId(id);
  }, []);

  return (
    <div className="app-shell">
      <Sidebar
        expanded={sidebarExpanded}
        status={status}
        filters={filters}
        activeView={view}
        activeFilterId={activeFilterId}
        adding={adding}
        removing={removing}
        onGallery={openGallery}
        onFavorites={openFavorites}
        onApplyFilter={handleApplyFilter}
        onDeleteFilter={handleDeleteFilter}
        onAddFolder={handleAddFolder}
        onRemoveFolder={handleRemoveFolderRequest}
        onRescan={handleRescan}
        onOpenSettings={() => setSettingsOpen(true)}
        onExpand={() => updatePreferences({ sidebarExpanded: true })}
      />
      {sidebarExpanded && (
        <button
          type="button"
          className="sidebar-scrim"
          aria-label="Close navigation"
          tabIndex={-1}
          onClick={() => updatePreferences({ sidebarExpanded: false })}
        />
      )}

      <div className="main-column">
        <TopBar
          sidebarExpanded={sidebarExpanded}
          onToggleSidebar={() =>
            updatePreferences({ sidebarExpanded: !preferencesRef.current.sidebarExpanded })
          }
          query={queryInput}
          onQueryChange={setQueryInput}
          onSubmit={() => setAppliedQuery(queryInput.trim())}
          sort={sort}
          onSortChange={setSort}
          density={density}
          onDensityChange={(nextDensity) => updatePreferences({ cardDensity: nextDensity })}
          scanning={scanning}
          canRescan={roots.length > 0}
          onRescan={handleRescan}
        />

        {showFilterRow && (
          <div className="filter-row" aria-label="Active filters">
            <div className="chips">
              {tokens.map((token, i) => (
                <span className="chip" key={`${token}-${i}`} title={token}>
                  <span className="chip-text">{token}</span>
                  <button
                    type="button"
                    className="chip-remove"
                    aria-label={`Remove filter ${token}`}
                    onClick={() => handleRemoveToken(token)}
                  >
                    <X size={12} strokeWidth={2} />
                  </button>
                </span>
              ))}
            </div>
            <div className="filter-actions">
              {savingFilter ? (
                <form
                  className="save-filter-form"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void handleSaveFilter();
                  }}
                >
                  <input
                    ref={filterInputRef}
                    className="save-filter-input"
                    type="text"
                    value={filterName}
                    maxLength={60}
                    placeholder="Filter name"
                    aria-label="Saved filter name"
                    onChange={(e) => setFilterName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Escape") {
                        e.stopPropagation();
                        setSavingFilter(false);
                        setFilterName("");
                      }
                    }}
                  />
                  <button
                    type="submit"
                    className="btn btn-small btn-primary"
                    disabled={!filterName.trim() || !effectiveQuery.trim()}
                  >
                    Save
                  </button>
                  <button
                    type="button"
                    className="icon-btn"
                    aria-label="Cancel saving filter"
                    onClick={() => {
                      setSavingFilter(false);
                      setFilterName("");
                    }}
                  >
                    <X size={15} />
                  </button>
                </form>
              ) : (
                effectiveQuery.trim() && (
                  <button
                    type="button"
                    className="btn btn-small btn-quiet"
                    onClick={() => setSavingFilter(true)}
                  >
                    <Plus size={14} strokeWidth={1.9} /> Save filter
                  </button>
                )
              )}
            </div>
          </div>
        )}

        <main className="content">
          {status && roots.length === 0 ? (
            <div className="welcome">
              <div className="welcome-mark" aria-hidden="true">
                <BrandMark size={38} />
              </div>
              <h1 className="welcome-title">MeirAI Lens</h1>
              <p className="welcome-body">
                Browse your AI images locally. Add one or more folders and MeirAI Lens reads
                prompts, models, seeds and settings straight from your files — nothing is
                uploaded, and your images are never modified.
              </p>
              <button
                type="button"
                className="btn btn-primary btn-large"
                disabled={adding}
                onClick={() => void handleAddFolder()}
              >
                {adding ? (
                  <LoaderCircle className="spin" size={16} />
                ) : (
                  <FolderPlus size={16} strokeWidth={1.8} />
                )}
                Add image folder
              </button>
              <div className="welcome-hint">
                Supports PNG, JPEG and WebP made with ComfyUI, Automatic1111, Forge, InvokeAI,
                NovelAI and Fooocus.
              </div>
            </div>
          ) : (
            <Gallery
              items={items}
              total={total}
              totalCapped={totalCapped}
              hasMore={hasMore}
              loading={loading}
              loadingMore={loadingMore}
              error={searchError}
              density={density}
              scanning={scanning}
              scanMessage={scanSummary(status)}
              hasActiveFilters={hasActiveFilters}
              resetKey={queryKey}
              focusTick={focusTick}
              onLoadMore={loadMore}
              onClearFilters={clearFilters}
              onVisibleChange={syncVisibleImages}
              revealedSpoilerIds={revealedSpoilerIds}
              onRevealSpoiler={revealSpoiler}
              onOpenDetail={setDetailId}
              onQuickLook={(id) => {
                setDetailId(null);
                setQuickId(id);
              }}
              onToggleFavorite={(card) => void toggleFavorite(card)}
              onToggleSpoiler={(card) => void toggleSpoiler(card)}
              onReveal={handleReveal}
              onOpenExternal={handleOpenExternal}
            />
          )}
        </main>
      </div>

      {detailCard && detailIndex >= 0 && (
        <DetailOverlay
          card={detailCard}
          hasPrev={detailIndex > 0}
          hasNext={detailIndex < items.length - 1}
          onPrev={() => setDetailId(items[detailIndex - 1].id)}
          onNext={() => setDetailId(items[detailIndex + 1].id)}
          onClose={() => {
            setDetailId(null);
            setFocusTick((t) => t + 1);
          }}
          onFilter={handleFilterFromDetail}
          onToggleFavorite={(card) => void toggleFavorite(card)}
          revealed={revealedSpoilerIds.has(detailCard.id)}
          onRevealSpoiler={revealSpoiler}
          onReveal={handleReveal}
          onOpenExternal={handleOpenExternal}
          onQuickLook={(id) => {
            setDetailId(null);
            setQuickId(id);
          }}
          notify={notify}
        />
      )}

      {quickCard && quickIndex >= 0 && (
        <QuickLook
          card={quickCard}
          index={quickIndex}
          total={total}
          hasPrev={quickIndex > 0}
          hasNext={quickIndex < items.length - 1}
          prevId={quickIndex > 0 ? items[quickIndex - 1].id : null}
          nextId={quickIndex < items.length - 1 ? items[quickIndex + 1].id : null}
          onPrev={() => setQuickId(items[quickIndex - 1].id)}
          onNext={() => setQuickId(items[quickIndex + 1].id)}
          onClose={() => {
            setQuickId(null);
            setFocusTick((t) => t + 1);
          }}
          onOpenDetail={openDetailFromQuick}
          onToggleFavorite={(card) => void toggleFavorite(card)}
          revealed={revealedSpoilerIds.has(quickCard.id)}
          onRevealSpoiler={revealSpoiler}
          onReveal={handleReveal}
          onOpenExternal={handleOpenExternal}
        />
      )}

      {settingsOpen && (
        <SettingsDialog
          status={status}
          preferences={preferences}
          adding={adding}
          removing={removing}
          suspended={removingRoot != null}
          folderTree={folderTree}
          folderTreeLoading={folderTreeLoading}
          folderTreeError={folderTreeError}
          folderBusyKey={folderBusyKey}
          onChange={updatePreferences}
          onClose={() => setSettingsOpen(false)}
          onAddFolder={() => void handleAddFolder()}
          onRemoveFolder={handleRemoveFolderRequest}
          onRescan={handleRescan}
          onToggleFolderHidden={(rootId, relPath, hide) =>
            void handleToggleFolderHidden(rootId, relPath, hide)
          }
          onShowAllFolders={() => void handleShowAllFolders()}
          onRefreshFolderTree={() => void reloadFolderTree()}
        />
      )}

      {removingRoot && (
        <RemoveRootDialog
          root={removingRoot}
          removing={removing}
          error={removeError}
          onCancel={handleCancelRemoveFolder}
          onConfirm={() => void handleConfirmRemoveFolder()}
        />
      )}

      <div
        className={`toast${toast ? " is-visible" : ""}${toast?.kind === "error" ? " is-error" : ""}`}
        role="status"
        aria-live="polite"
      >
        {toast?.message}
      </div>
    </div>
  );
}
