import { useEffect, useRef } from "react";
import { PanelLeft, RefreshCw, Search, X } from "lucide-react";
import type { CardDensity, SortKey } from "../types";

interface Props {
  sidebarExpanded: boolean;
  onToggleSidebar: () => void;
  query: string;
  onQueryChange: (value: string) => void;
  onSubmit: () => void;
  sort: SortKey;
  onSortChange: (sort: SortKey) => void;
  density: CardDensity;
  onDensityChange: (density: CardDensity) => void;
  scanning: boolean;
  canRescan: boolean;
  onRescan: () => void;
}

const DENSITIES: Array<{ key: CardDensity; label: string; title: string }> = [
  { key: "small", label: "S", title: "Small cards" },
  { key: "medium", label: "M", title: "Medium cards" },
  { key: "large", label: "L", title: "Large cards" },
];

export function TopBar({
  sidebarExpanded,
  onToggleSidebar,
  query,
  onQueryChange,
  onSubmit,
  sort,
  onSortChange,
  density,
  onDensityChange,
  scanning,
  canRescan,
  onRescan,
}: Props) {
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && (e.key.toLowerCase() === "k" || e.key.toLowerCase() === "f")) {
        e.preventDefault();
        inputRef.current?.focus();
        inputRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <header className="topbar">
      <button
        type="button"
        className="icon-btn topbar-menu"
        aria-label={sidebarExpanded ? "Collapse navigation" : "Expand navigation"}
        aria-expanded={sidebarExpanded}
        title={sidebarExpanded ? "Collapse navigation" : "Expand navigation"}
        onClick={onToggleSidebar}
      >
        <PanelLeft size={18} strokeWidth={1.7} />
      </button>

      <form
        className="search-form"
        role="search"
        onSubmit={(e) => {
          e.preventDefault();
          onSubmit();
        }}
      >
        <Search className="search-icon" size={16} strokeWidth={1.8} aria-hidden="true" />
        <input
          ref={inputRef}
          className="search-input"
          type="text"
          value={query}
          spellCheck={false}
          autoComplete="off"
          autoCorrect="off"
          placeholder="Search prompts, models, seeds…"
          aria-label="Search images by metadata"
          title={'Try: prompt:"red fox" steps:>=30 model:sdxl -negative:blurry is:favorite'}
          onChange={(e) => onQueryChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape" && query) {
              e.stopPropagation();
              onQueryChange("");
            }
          }}
        />
        {query && (
          <button
            type="button"
            className="icon-btn search-clear"
            aria-label="Clear search"
            title="Clear search"
            onClick={() => onQueryChange("")}
          >
            <X size={15} strokeWidth={1.8} />
          </button>
        )}
        <kbd className="search-kbd" title="Focus search">
          Ctrl K
        </kbd>
      </form>

      <div className="topbar-right">
        <label className="sort-control" title="Sort results">
          <span className="sr-only">Sort results</span>
          <select
            className="sort-select"
            value={sort === "oldest" ? "oldest" : "newest"}
            onChange={(e) => onSortChange(e.target.value as SortKey)}
          >
            <option value="newest">Newest</option>
            <option value="oldest">Oldest</option>
          </select>
        </label>
        <div className="density-control" role="group" aria-label="Card size">
          {DENSITIES.map((d) => (
            <button
              key={d.key}
              type="button"
              className={`density-btn${density === d.key ? " is-active" : ""}`}
              aria-label={d.title}
              aria-pressed={density === d.key}
              title={d.title}
              onClick={() => onDensityChange(d.key)}
            >
              {d.label}
            </button>
          ))}
        </div>
        <button
          type="button"
          className="icon-btn topbar-rescan"
          aria-label={scanning ? "Scanning folders" : "Scan folders"}
          title={scanning ? "Scan in progress" : "Scan folders for new images"}
          disabled={scanning || !canRescan}
          onClick={onRescan}
        >
          <RefreshCw className={`icon${scanning ? " spin" : ""}`} size={17} strokeWidth={1.7} />
        </button>
      </div>
    </header>
  );
}
