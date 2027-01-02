import {
  Bookmark,
  FolderPlus,
  Heart,
  Images,
  Lock,
  RefreshCw,
  Settings,
  Trash2,
  X,
} from "lucide-react";
import type { LibraryStatus, RootInfo, SavedFilter, ViewMode } from "../types";
import { basename } from "../lib/format";
import { BrandMark } from "./BrandMark";

interface Props {
  expanded: boolean;
  status: LibraryStatus | null;
  filters: SavedFilter[];
  activeView: ViewMode;
  activeFilterId: number | null;
  adding: boolean;
  removing: boolean;
  onGallery: () => void;
  onFavorites: () => void;
  onApplyFilter: (filter: SavedFilter) => void;
  onDeleteFilter: (id: number) => void;
  onAddFolder: () => void;
  onRemoveFolder: (root: RootInfo) => void;
  onRescan: () => void;
  onOpenSettings: () => void;
  onExpand: () => void;
}

export function Sidebar({
  expanded,
  status,
  filters,
  activeView,
  activeFilterId,
  adding,
  removing,
  onGallery,
  onFavorites,
  onApplyFilter,
  onDeleteFilter,
  onAddFolder,
  onRemoveFolder,
  onRescan,
  onOpenSettings,
  onExpand,
}: Props) {
  const scanning = !!status?.scan.running;
  const favoritesActive = activeView === "favorites" && activeFilterId == null;
  const galleryActive = activeView === "all" && activeFilterId == null;

  return (
    <aside
      className={`sidebar${expanded ? " is-expanded" : ""}`}
      aria-label="Library navigation"
    >
      <div className="brand" title="MeirAI Lens">
        <div className="brand-mark" aria-hidden="true">
          <BrandMark size={21} />
        </div>
        {expanded && <div className="brand-name">MeirAI Lens</div>}
      </div>

      <nav className="side-nav" aria-label="Views">
        <button
          type="button"
          className={`side-item${galleryActive ? " is-active" : ""}`}
          title="Gallery"
          onClick={onGallery}
        >
          <Images size={18} strokeWidth={1.7} />
          {expanded && <span className="side-label">Gallery</span>}
        </button>
        <button
          type="button"
          className={`side-item${favoritesActive ? " is-active" : ""}`}
          title="Favorites"
          onClick={onFavorites}
        >
          <Heart size={18} strokeWidth={1.7} />
          {expanded && <span className="side-label">Favorites</span>}
          {expanded && (status?.favoriteCount ?? 0) > 0 && (
            <span className="side-count">{status?.favoriteCount}</span>
          )}
        </button>
      </nav>

      <div className="side-section">
        <button
          type="button"
          className="side-heading"
          title="Saved filters"
          onClick={() => {
            if (!expanded) onExpand();
          }}
        >
          <Bookmark size={15} strokeWidth={1.7} />
          {expanded && <span>Saved filters</span>}
        </button>
        {expanded && (
          <div className="side-list">
            {filters.length === 0 && (
              <div className="side-empty">
                Search for something, then use “Save filter” above the gallery.
              </div>
            )}
            {filters.map((f) => (
              <div
                key={f.id}
                className={`side-filter${activeFilterId === f.id ? " is-active" : ""}`}
              >
                <button
                  type="button"
                  className="side-filter-main"
                  title={`${f.name}\n${f.query}`}
                  onClick={() => onApplyFilter(f)}
                >
                  <span className="side-filter-name">{f.name}</span>
                  <span className="side-filter-query">{f.query}</span>
                </button>
                <button
                  type="button"
                  className="side-filter-delete"
                  aria-label={`Delete saved filter ${f.name}`}
                  title="Delete saved filter"
                  onClick={() => onDeleteFilter(f.id)}
                >
                  <X size={13} strokeWidth={1.9} />
                </button>
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="side-section side-folders">
        <button
          type="button"
          className="side-heading"
          title="Folders"
          onClick={() => {
            if (!expanded) onExpand();
          }}
        >
          <FolderPlus size={15} strokeWidth={1.7} />
          {expanded && <span>Folders</span>}
        </button>
        {expanded && (
          <>
            <div className="side-list">
              {(status?.roots ?? []).length === 0 && (
                <div className="side-empty">No folders added yet.</div>
              )}
              {(status?.roots ?? []).map((root) => (
                <div
                  key={root.id}
                  className={`side-root${root.online ? "" : " is-offline"}`}
                  title={root.path}
                >
                  <span
                    className={`root-dot${root.online ? " is-online" : ""}`}
                    aria-label={root.online ? "Online" : "Offline"}
                  />
                  <span className="side-root-name">{basename(root.path)}</span>
                  <span className="side-root-count">{root.imageCount.toLocaleString("en-US")}</span>
                  <button
                    type="button"
                    className="side-root-remove"
                    aria-label={`Remove folder ${basename(root.path)}`}
                    title={
                      scanning
                        ? "Wait for the current scan to finish"
                        : removing
                          ? "Removing a folder…"
                          : "Remove folder from library"
                    }
                    disabled={scanning || removing}
                    onClick={() => onRemoveFolder(root)}
                  >
                    <Trash2 size={13} strokeWidth={1.8} />
                  </button>
                </div>
              ))}
            </div>
            <div className="side-folder-actions">
              <button
                type="button"
                className="btn btn-quiet btn-small"
                disabled={adding || scanning || removing}
                title={scanning ? "Wait for the current scan to finish" : "Add an image folder"}
                onClick={onAddFolder}
              >
                <FolderPlus size={14} strokeWidth={1.8} /> Add folder
              </button>
              <button
                type="button"
                className="btn btn-quiet btn-small"
                disabled={scanning || removing || (status?.roots ?? []).length === 0}
                title={scanning ? "Scan already running" : "Scan all folders again"}
                onClick={onRescan}
              >
                <RefreshCw
                  size={14}
                  strokeWidth={1.8}
                  className={scanning ? "spin" : undefined}
                />
                {scanning ? "Scanning" : "Rescan"}
              </button>
            </div>
          </>
        )}
      </div>

      <div className="side-settings-wrap">
        <button
          type="button"
          className="side-item side-settings-btn"
          title="Settings (Ctrl+,)"
          aria-label="Open settings"
          onClick={onOpenSettings}
        >
          <Settings size={18} strokeWidth={1.7} />
          {expanded && <span className="side-label">Settings</span>}
        </button>
      </div>

      <div className="side-bottom" title="Images are never modified">
        <Lock size={15} strokeWidth={1.7} />
        {expanded && <span>Local &amp; read-only</span>}
      </div>
    </aside>
  );
}
