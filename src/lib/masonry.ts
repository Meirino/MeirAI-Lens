/**
 * Deterministic virtualized masonry layout.
 *
 * Each card's height is known from its stored dimensions plus the fixed action
 * strip (and optional caption block). Cards are placed into the shortest lane
 * in result order. Virtualization then binary-searches each lane by vertical
 * position, so scrolling costs O(columns log n) rather than O(n) per frame.
 */

export interface MasonryItem {
  id: number;
  width: number | null;
  height: number | null;
}

export interface MasonryOptions {
  targetWidth: number;
  gap: number;
  actionHeight: number;
  captionHeight?: number;
  fallbackAspect?: number;
}

export interface PlacedItem<T extends MasonryItem> {
  item: T;
  index: number;
  lane: number;
  x: number;
  y: number;
  width: number;
  imageHeight: number;
  height: number;
}

export interface MasonryLayout<T extends MasonryItem> {
  columns: number;
  columnWidth: number;
  height: number;
  placed: PlacedItem<T>[];
  lanes: PlacedItem<T>[][];
  byId: Map<number, PlacedItem<T>>;
  gap: number;
}

/** Aspect ratios are gently clamped so extreme panoramas do not become slivers. */
export const MIN_ASPECT = 0.35;
export const MAX_ASPECT = 3.0;

export function computeMasonry<T extends MasonryItem>(
  items: T[],
  containerWidth: number,
  opts: MasonryOptions,
): MasonryLayout<T> {
  const gap = opts.gap;
  const width = Math.max(0, containerWidth);
  const cols = Math.max(
    1,
    Math.floor((width + gap) / (Math.max(80, opts.targetWidth) + gap)),
  );
  const columnWidth = Math.max(40, (width - gap * (cols - 1)) / cols);
  const laneHeights = new Array<number>(cols).fill(0);
  const placed: PlacedItem<T>[] = [];
  const lanes: PlacedItem<T>[][] = Array.from({ length: cols }, () => []);
  const byId = new Map<number, PlacedItem<T>>();
  const caption = opts.captionHeight ?? 0;
  const fallback = opts.fallbackAspect ?? 1;

  for (let index = 0; index < items.length; index++) {
    const item = items[index];
    let lane = 0;
    for (let c = 1; c < cols; c++) {
      if (laneHeights[c] < laneHeights[lane] - 0.001) lane = c;
    }
    const rawAspect =
      item.width && item.height && item.width > 0 && item.height > 0
        ? item.width / item.height
        : fallback;
    const aspect = Math.min(MAX_ASPECT, Math.max(MIN_ASPECT, rawAspect));
    const imageHeight = Math.round(columnWidth / aspect);
    const height = opts.actionHeight + imageHeight + caption;
    const x = Math.round(lane * (columnWidth + gap) * 100) / 100;
    const y = laneHeights[lane];
    const p: PlacedItem<T> = {
      item,
      index,
      lane,
      x,
      y,
      width: columnWidth,
      imageHeight,
      height,
    };
    placed.push(p);
    lanes[lane].push(p);
    byId.set(item.id, p);
    laneHeights[lane] += height + gap;
  }
  const totalHeight =
    placed.length === 0 ? 0 : Math.max(...laneHeights) - gap;
  return {
    columns: cols,
    columnWidth,
    height: Math.max(0, totalHeight),
    placed,
    lanes,
    byId,
    gap,
  };
}

/**
 * Return only the cards whose vertical extent intersects the viewport plus
 * overscan. Each lane is sorted by y because items are appended in order.
 */
export function visibleItems<T extends MasonryItem>(
  layout: MasonryLayout<T>,
  scrollTop: number,
  viewportHeight: number,
  overscan: number,
): PlacedItem<T>[] {
  const top = scrollTop - overscan;
  const bottom = scrollTop + viewportHeight + overscan;
  const out: PlacedItem<T>[] = [];
  for (const lane of layout.lanes) {
    // First item whose bottom edge is below the visible top.
    let lo = 0;
    let hi = lane.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      const p = lane[mid];
      if (p.y + p.height < top) lo = mid + 1;
      else hi = mid;
    }
    for (let i = lo; i < lane.length; i++) {
      const p = lane[i];
      if (p.y > bottom) break;
      out.push(p);
    }
  }
  return out;
}
