import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { LoaderCircle, SearchX } from "lucide-react";
import type { CardDensity, ImageCard as ImageCardType } from "../types";
import {
  computeMasonry,
  visibleItems,
  type MasonryLayout,
} from "../lib/masonry";
import { ImageCard, type CardActions } from "./ImageCard";

const ACTION_HEIGHT = 34;
const GAP = 8;
const OVERSCAN = 600;
const TARGET_WIDTH: Record<CardDensity, number> = {
  small: 170,
  medium: 230,
  large: 310,
};

interface Props extends CardActions {
  items: ImageCardType[];
  total: number;
  totalCapped: boolean;
  hasMore: boolean;
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  density: CardDensity;
  scanning: boolean;
  scanMessage: string;
  hasActiveFilters: boolean;
  /** Changing this (query / sort / view) scrolls back to the top. */
  resetKey: string;
  /** Incremented when an overlay closes so focus returns to the active card. */
  focusTick: number;
  onLoadMore: () => void;
  onClearFilters: () => void;
  /** Reports the current viewport image IDs for cache-budget protection. */
  onVisibleChange?: (ids: number[]) => void;
  /** Spoiled images temporarily revealed for this session. */
  revealedSpoilerIds: ReadonlySet<number>;
  onRevealSpoiler: (id: number) => void;
}

export function Gallery({
  items,
  total,
  totalCapped,
  hasMore,
  loading,
  loadingMore,
  error,
  density,
  scanning,
  scanMessage,
  hasActiveFilters,
  resetKey,
  focusTick,
  onLoadMore,
  onClearFilters,
  onVisibleChange,
  revealedSpoilerIds,
  onRevealSpoiler,
  ...actions
}: Props) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLDivElement | null>(null);
  const rafRef = useRef(0);
  const pendingFocusRef = useRef<number | null>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [scrollTop, setScrollTop] = useState(0);
  const [activeId, setActiveId] = useState<number | null>(null);

  const layout: MasonryLayout<ImageCardType> = useMemo(
    () =>
      computeMasonry(items, size.width, {
        targetWidth: TARGET_WIDTH[density],
        gap: GAP,
        actionHeight: ACTION_HEIGHT,
        fallbackAspect: 1,
      }),
    [items, size.width, density],
  );

  const visible = useMemo(
    () => visibleItems(layout, scrollTop, size.height, OVERSCAN),
    [layout, scrollTop, size.height],
  );

  // Measure the scroll viewport; ResizeObserver covers sidebar toggles and
  // window resizes without a window-level resize listener.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const measure = () => {
      // `.gallery-scroll` has 12px horizontal padding on each side; the canvas
      // is the usable width. Vertical padding is handled by scroll offsets.
      const width = Math.max(0, el.clientWidth - 24);
      const height = Math.max(0, el.clientHeight);
      setSize((prev) => (prev.width === width && prev.height === height ? prev : { width, height }));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // New query / sort / view: return to the top and drop keyboard focus state.
  useEffect(() => {
    pendingFocusRef.current = null;
    setActiveId(null);
    setScrollTop(0);
    const el = scrollRef.current;
    if (el) el.scrollTop = 0;
  }, [resetKey]);

  // Keep the active id valid when the result set changes (e.g. after favoriting
  // inside the Favorites view or reloading a query).
  useEffect(() => {
    if (activeId != null && !layout.byId.has(activeId)) {
      if (pendingFocusRef.current === activeId) pendingFocusRef.current = null;
      setActiveId(null);
    }
  }, [layout, activeId]);

  const handleScroll = useCallback(() => {
    if (rafRef.current) return;
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = 0;
      const el = scrollRef.current;
      if (el) setScrollTop(el.scrollTop);
    });
  }, []);

  useEffect(() => {
    return () => {
      if (rafRef.current) cancelAnimationFrame(rafRef.current);
    };
  }, []);

  // Infinite scroll: fetch the next keyset page before the user reaches the end.
  useEffect(() => {
    if (!hasMore || loading || loadingMore) return;
    const distanceToBottom = layout.height - (scrollTop + size.height);
    if (items.length > 0 && distanceToBottom < 1100) {
      onLoadMore();
    }
  }, [hasMore, loading, loadingMore, layout.height, scrollTop, size.height, items.length, onLoadMore]);

  // Keyboard navigation only focuses a card once it is mounted in the visible
  // window. Ordinary wheel scrolling must never steal focus from the search box.
  useEffect(() => {
    const pending = pendingFocusRef.current;
    if (pending == null) return;
    const root = canvasRef.current;
    if (!root) return;
    const el = root.querySelector<HTMLElement>(`[data-card-id="${pending}"]`);
    if (el) {
      if (document.activeElement !== el) el.focus({ preventScroll: true });
      pendingFocusRef.current = null;
    }
  }, [activeId, visible]);

  // Return focus to the active (or first visible) card after an overlay closes.
  useEffect(() => {
    if (focusTick <= 0) return;
    const root = canvasRef.current;
    if (!root) return;
    const targetId =
      activeId != null && layout.byId.has(activeId) ? activeId : visible[0]?.item.id;
    if (targetId == null) return;
    const el = root.querySelector<HTMLElement>(`[data-card-id="${targetId}"]`);
    el?.focus({ preventScroll: true });
    // Only react to the explicit restore signal.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusTick]);

  // Report the current viewport to the backend (debounced) so LRU cache
  // pruning never evicts visible thumbnails/previews.
  useEffect(() => {
    if (!onVisibleChange) return;
    const ids = visible.map((p) => p.item.id);
    const id = window.setTimeout(() => onVisibleChange(ids), 120);
    return () => window.clearTimeout(id);
  }, [visible, onVisibleChange]);

  const visibleIds = useMemo(() => new Set(visible.map((p) => p.item.id)), [visible]);
  const tabStopId = useMemo(() => {
    if (activeId != null && visibleIds.has(activeId)) return activeId;
    if (visible.length > 0) return visible[0].item.id;
    return items[0]?.id ?? null;
  }, [activeId, visible, visibleIds, items]);

  const moveTo = useCallback(
    (nextIndex: number) => {
      const clamped = Math.max(0, Math.min(items.length - 1, nextIndex));
      const target = layout.placed[clamped];
      const el = scrollRef.current;
      if (!target || !el) return;
      const top = target.y;
      const bottom = target.y + target.height;
      const viewTop = scrollTop;
      const viewBottom = scrollTop + size.height;
      if (top < viewTop + 8 || bottom > viewBottom - 8) {
        const desired = Math.max(
          0,
          Math.min(top - 72, layout.height - size.height),
        );
        el.scrollTo({ top: desired, behavior: "auto" });
        setScrollTop(desired);
      }
      pendingFocusRef.current = target.item.id;
      setActiveId(target.item.id);
    },
    [items.length, layout, scrollTop, size.height],
  );

  const currentId = activeId ?? visible[0]?.item.id ?? items[0]?.id ?? null;

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      if (items.length === 0) return;
      const curPlaced = currentId != null ? layout.byId.get(currentId) : undefined;
      const curIndex = curPlaced ? curPlaced.index : 0;
      const currentItem = items[curIndex];
      switch (e.key) {
        case "ArrowRight":
          e.preventDefault();
          moveTo(curIndex + 1);
          return;
        case "ArrowLeft":
          e.preventDefault();
          moveTo(curIndex - 1);
          return;
        case "ArrowDown":
          e.preventDefault();
          moveTo(curIndex + layout.columns);
          return;
        case "ArrowUp":
          e.preventDefault();
          moveTo(curIndex - layout.columns);
          return;
        case "Home":
          e.preventDefault();
          moveTo(0);
          return;
        case "End":
          e.preventDefault();
          moveTo(items.length - 1);
          return;
        case "Enter": {
          if (!currentItem) return;
          e.preventDefault();
          setActiveId(currentItem.id);
          actions.onOpenDetail(currentItem.id);
          return;
        }
        case " ": {
          if (!currentItem) return;
          e.preventDefault();
          setActiveId(currentItem.id);
          actions.onQuickLook(currentItem.id);
          return;
        }
        case "f":
        case "F": {
          if (!currentItem) return;
          e.preventDefault();
          actions.onToggleFavorite(currentItem);
          return;
        }
        default:
          return;
      }
    },
    [items, currentId, layout, moveTo, actions],
  );

  let overlay: React.ReactNode = null;
  if (error && items.length === 0) {
    overlay = (
      <div className="gallery-state">
        <SearchX size={28} strokeWidth={1.5} />
        <div className="gallery-state-title">Search problem</div>
        <div className="gallery-state-body">{error}</div>
        {hasActiveFilters && (
          <button type="button" className="btn" onClick={onClearFilters}>
            Clear filters
          </button>
        )}
      </div>
    );
  } else if (items.length === 0) {
    if (loading || scanning) {
      overlay = (
        <div className="gallery-state">
          <LoaderCircle className="spin" size={26} strokeWidth={1.6} />
          <div className="gallery-state-title">
            {scanning ? "Indexing your folders" : "Searching"}
          </div>
          <div className="gallery-state-body">
            {scanning ? scanMessage || "Reading metadata and building thumbnails…" : "Reading the catalog…"}
          </div>
        </div>
      );
    } else {
      overlay = (
        <div className="gallery-state">
          <SearchX size={28} strokeWidth={1.5} />
          <div className="gallery-state-title">
            {hasActiveFilters ? "No images match these filters" : "No images yet"}
          </div>
          <div className="gallery-state-body">
            {hasActiveFilters
              ? "Try removing a filter or using fewer words."
              : "Add a folder of AI-generated images to get started."}
          </div>
          {hasActiveFilters && (
            <button type="button" className="btn" onClick={onClearFilters}>
              Clear filters
            </button>
          )}
        </div>
      );
    }
  }

  const statusParts: string[] = [];
  if (scanning) {
    if (scanMessage) statusParts.push(scanMessage);
  } else if (total > 0) {
    statusParts.push(`${total.toLocaleString("en-US")}${totalCapped ? "+" : ""} ${total === 1 && !totalCapped ? "image" : "images"}`);
    if (items.length < total) statusParts.push(`${items.length.toLocaleString("en-US")} loaded`);
  }

  return (
    <div className="gallery-wrap">
      <div
        ref={scrollRef}
        className="gallery-scroll"
        onScroll={handleScroll}
        onKeyDown={handleKeyDown}
        role="grid"
        aria-label="Image gallery"
        aria-rowcount={items.length}
        aria-colcount={layout.columns}
      >
        <div
          ref={canvasRef}
          className="gallery-canvas"
          style={{
            height: layout.height,
            minHeight: items.length === 0 ? 0 : undefined,
          }}
        >
          {visible.map((p) => (
            <ImageCard
              key={p.item.id}
              card={p.item}
              x={p.x}
              y={p.y}
              width={p.width}
              imageHeight={p.imageHeight}
              actionHeight={ACTION_HEIGHT}
              tabStop={tabStopId === p.item.id}
              active={activeId === p.item.id}
              revealed={revealedSpoilerIds.has(p.item.id)}
              onFocusCard={setActiveId}
              onRevealSpoiler={onRevealSpoiler}
              onOpenDetail={(id) => {
                setActiveId(id);
                actions.onOpenDetail(id);
              }}
              onQuickLook={(id) => {
                setActiveId(id);
                actions.onQuickLook(id);
              }}
              onToggleFavorite={(card) => {
                setActiveId(card.id);
                actions.onToggleFavorite(card);
              }}
              onToggleSpoiler={(card) => {
                setActiveId(card.id);
                actions.onToggleSpoiler(card);
              }}
              onReveal={actions.onReveal}
              onOpenExternal={actions.onOpenExternal}
            />
          ))}
        </div>
      </div>
      {overlay && <div className="gallery-overlay">{overlay}</div>}
      {loading && items.length > 0 && <div className="gallery-loading-bar" />}
      {items.length > 0 && (
        <div className="gallery-footer">
          <span className="gallery-info">
            {statusParts.length > 0 ? statusParts.join(" · ") : null}
            {loadingMore && (
              <>
                <span className="dot-sep">·</span>
                <LoaderCircle className="spin" size={12} /> Loading more
              </>
            )}
            {error && items.length > 0 && <span className="gallery-error-inline"> · {error}</span>}
          </span>
        </div>
      )}
    </div>
  );
}
