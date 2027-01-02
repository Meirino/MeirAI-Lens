import { useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  FolderOpen,
  FolderPlus,
  Info,
  LoaderCircle,
  Palette,
  RefreshCw,
  Trash2,
  X,
} from "lucide-react";
import appPackage from "../../package.json";
import type { AppSettings, LibraryStatus, RootFolderTree, RootInfo } from "../types";
import { basename } from "../lib/format";
import {
  CARD_DENSITY_OPTIONS,
  SCAN_PROFILE_OPTIONS,
  THEME_FAMILIES,
  THEME_LABELS,
} from "../lib/preferences";
import { BrandMark } from "./BrandMark";
import { FolderVisibilityTree } from "./FolderVisibilityTree";

type SettingsSection = "appearance" | "folders" | "about";

interface Props {
  status: LibraryStatus | null;
  preferences: AppSettings;
  adding: boolean;
  removing: boolean;
  /** True while the removal confirmation dialog is stacked above Settings. */
  suspended: boolean;
  folderTree: RootFolderTree[] | null;
  folderTreeLoading: boolean;
  folderTreeError: string | null;
  folderBusyKey: string | null;
  onChange: (patch: Partial<AppSettings>) => void;
  onClose: () => void;
  onAddFolder: () => void;
  onRemoveFolder: (root: RootInfo) => void;
  onRescan: () => void;
  onToggleFolderHidden: (rootId: number, relPath: string, hide: boolean) => void;
  onShowAllFolders: () => void;
  onRefreshFolderTree: () => void;
}

const APP_VERSION = appPackage.version;

const TABS: ReadonlyArray<{
  id: SettingsSection;
  label: string;
  icon: typeof Palette;
}> = [
  { id: "appearance", label: "Appearance", icon: Palette },
  { id: "folders", label: "Folders", icon: FolderOpen },
  { id: "about", label: "About", icon: Info },
];

export function SettingsDialog({
  status,
  preferences,
  adding,
  removing,
  suspended,
  folderTree,
  folderTreeLoading,
  folderTreeError,
  folderBusyKey,
  onChange,
  onClose,
  onAddFolder,
  onRemoveFolder,
  onRescan,
  onToggleFolderHidden,
  onShowAllFolders,
  onRefreshFolderTree,
}: Props) {
  const [section, setSection] = useState<SettingsSection>("appearance");
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const tabRefs = useRef<Record<SettingsSection, HTMLButtonElement | null>>({
    appearance: null,
    folders: null,
    about: null,
  });

  const scanning = !!status?.scan.running;
  const roots = status?.roots ?? [];

  // Focus the dialog, retain the prior focus target, and restore it on close.
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    dialogRef.current?.focus();
    return () => {
      previous?.focus?.();
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (suspended) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
        return;
      }
      if (e.key === "Tab") {
        const focusable = dialogRef.current?.querySelectorAll<HTMLElement>(
          'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), [tabindex]:not([tabindex="-1"])',
        );
        if (!focusable || focusable.length === 0) return;
        const first = focusable[0];
        const last = focusable[focusable.length - 1];
        if (e.shiftKey && (document.activeElement === first || document.activeElement === dialogRef.current)) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [suspended, onClose]);

  const onTabKeyDown = (e: React.KeyboardEvent, index: number) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") {
      return;
    }
    e.preventDefault();
    let nextIndex = index;
    if (e.key === "ArrowDown") nextIndex = (index + 1) % TABS.length;
    if (e.key === "ArrowUp") nextIndex = (index - 1 + TABS.length) % TABS.length;
    if (e.key === "Home") nextIndex = 0;
    if (e.key === "End") nextIndex = TABS.length - 1;
    const next = TABS[nextIndex].id;
    setSection(next);
    tabRefs.current[next]?.focus();
  };

  const panelTitle = useMemo(
    () => TABS.find((tab) => tab.id === section)?.label ?? "Settings",
    [section],
  );

  return (
    <div
      className="modal-backdrop settings-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !suspended) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="settings-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-title"
        tabIndex={-1}
      >
        <header className="settings-header">
          <div>
            <h2 id="settings-title">Settings</h2>
            <p className="settings-subtitle">Changes apply and save automatically.</p>
          </div>
          <button
            ref={closeRef}
            type="button"
            className="icon-btn"
            aria-label="Close settings"
            title="Close settings (Esc)"
            disabled={suspended}
            onClick={onClose}
          >
            <X size={17} strokeWidth={1.8} />
          </button>
        </header>

        <div className="settings-layout">
          <nav
            className="settings-nav"
            aria-label="Settings sections"
            role="tablist"
            aria-orientation="vertical"
          >
            {TABS.map((tab, index) => {
              const Icon = tab.icon;
              const active = section === tab.id;
              return (
                <button
                  key={tab.id}
                  ref={(el) => {
                    tabRefs.current[tab.id] = el;
                  }}
                  type="button"
                  role="tab"
                  id={`settings-tab-${tab.id}`}
                  aria-selected={active}
                  aria-controls={`settings-panel-${tab.id}`}
                  tabIndex={active ? 0 : -1}
                  className={`settings-tab${active ? " is-active" : ""}`}
                  onClick={() => setSection(tab.id)}
                  onKeyDown={(e) => onTabKeyDown(e, index)}
                >
                  <Icon size={16} strokeWidth={1.8} />
                  <span>{tab.label}</span>
                </button>
              );
            })}
          </nav>

          <section
            key={section}
            className="settings-panel"
            id={`settings-panel-${section}`}
            role="tabpanel"
            aria-labelledby={`settings-tab-${section}`}
            aria-label={panelTitle}
          >
            {section === "appearance" && (
              <>
                <div className="settings-section-head">
                  <h3>Appearance</h3>
                  <p>Choose how MeirAI Lens looks and how large gallery cards appear.</p>
                </div>

                <div className="settings-card">
                  <div className="settings-row">
                    <div className="settings-row-copy">
                      <div className="settings-row-title">Theme</div>
                      <div className="settings-row-desc">
                        Choose one of 14 explicit palettes. Changes apply immediately and
                        are saved automatically.
                      </div>
                    </div>
                    <div className="theme-current" title="Current theme">
                      <span className="theme-current-swatch" aria-hidden="true" />
                      <span>{THEME_LABELS[preferences.theme]}</span>
                    </div>
                  </div>

                  <div className="settings-divider" />

                  <div className="theme-picker" role="group" aria-label="Theme">
                    {THEME_FAMILIES.map((family) => (
                      <div className="theme-family" key={family.id}>
                        <div className="theme-family-name">{family.name}</div>
                        <div className="theme-options">
                          {family.options.map((option) => {
                            const active = preferences.theme === option.id;
                            return (
                              <button
                                key={option.id}
                                type="button"
                                className={`theme-option${active ? " is-active" : ""}`}
                                aria-label={`${option.label} theme`}
                                aria-pressed={active}
                                title={option.label}
                                onClick={() => onChange({ theme: option.id })}
                              >
                                <span
                                  className="theme-option-preview"
                                  aria-hidden="true"
                                  style={{
                                    background: option.preview.canvas,
                                    borderColor: option.preview.surface,
                                  }}
                                >
                                  <span
                                    className="theme-option-surface"
                                    style={{ background: option.preview.surface }}
                                  />
                                  <span
                                    className="theme-option-text"
                                    style={{ background: option.preview.text }}
                                  />
                                  <span
                                    className="theme-option-accent"
                                    style={{ background: option.preview.interactive }}
                                  />
                                  <span
                                    className="theme-option-accent is-secondary"
                                    style={{ background: option.preview.accent }}
                                  />
                                </span>
                                <span className="theme-option-copy">
                                  <span className="theme-option-name">{option.label}</span>
                                  <span className="theme-option-mode">
                                    {option.mode === "light" ? "Light" : "Dark"}
                                  </span>
                                </span>
                                {active && (
                                  <Check
                                    className="theme-option-check"
                                    size={14}
                                    strokeWidth={2.2}
                                  />
                                )}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    ))}
                  </div>
                </div>

                <div className="settings-card">
                  <div className="settings-row">
                    <div className="settings-row-copy">
                      <div className="settings-row-title">Card density</div>
                      <div className="settings-row-desc">
                        Size of gallery cards. Changes apply immediately and are saved
                        automatically.
                      </div>
                    </div>
                    <div
                      className="density-control settings-density"
                      role="group"
                      aria-label="Card size"
                    >
                      {CARD_DENSITY_OPTIONS.map((option) => (
                        <button
                          key={option.key}
                          type="button"
                          className={`density-btn${
                            preferences.cardDensity === option.key ? " is-active" : ""
                          }`}
                          aria-label={option.title}
                          aria-pressed={preferences.cardDensity === option.key}
                          title={`${option.title} — ${option.description}`}
                          onClick={() => onChange({ cardDensity: option.key })}
                        >
                          {option.label}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="settings-divider" />

                  <div className="settings-row">
                    <div className="settings-row-copy">
                      <div className="settings-row-title">Folder scan profile</div>
                      <div className="settings-row-desc">
                        Auto detects spinning HDDs (single reader avoids seek thrash) and
                        keeps parallel scans for SSDs. Applied on the next scan.
                      </div>
                    </div>
                    <div
                      className="scan-profile-options"
                      role="group"
                      aria-label="Folder scan profile"
                    >
                      {SCAN_PROFILE_OPTIONS.map((option) => (
                        <button
                          key={option.key}
                          type="button"
                          className={`scan-profile-btn${
                            preferences.scanProfile === option.key ? " is-active" : ""
                          }`}
                          aria-label={`Scan profile ${option.label}`}
                          aria-pressed={preferences.scanProfile === option.key}
                          title={`${option.label} — ${option.description}`}
                          onClick={() => onChange({ scanProfile: option.key })}
                        >
                          {option.label}
                        </button>
                      ))}
                    </div>
                  </div>
                </div>
              </>
            )}

            {section === "folders" && (
              <>
                <div className="settings-section-head">
                  <h3>Folders</h3>
                  <p>
                    Add, rescan, or remove image folders. Removing a folder never modifies
                    original files on disk.
                  </p>
                </div>

                <div className="settings-actions-bar">
                  <button
                    type="button"
                    className="btn btn-small btn-primary"
                    disabled={adding || scanning || removing}
                    title={
                      scanning
                        ? "Wait for the current scan to finish"
                        : adding
                          ? "Choosing a folder…"
                          : "Add an image folder"
                    }
                    onClick={onAddFolder}
                  >
                    {adding ? (
                      <LoaderCircle className="spin" size={14} strokeWidth={1.8} />
                    ) : (
                      <FolderPlus size={14} strokeWidth={1.8} />
                    )}
                    Add folder
                  </button>
                  <button
                    type="button"
                    className="btn btn-small"
                    disabled={scanning || removing || roots.length === 0}
                    title={scanning ? "Scan already running" : "Scan all folders again"}
                    onClick={onRescan}
                  >
                    <RefreshCw
                      className={scanning ? "spin" : undefined}
                      size={14}
                      strokeWidth={1.8}
                    />
                    {scanning ? "Scanning" : "Rescan"}
                  </button>
                  {scanning && status?.scan.message && (
                    <span className="settings-actions-note" title={status.scan.message}>
                      {status.scan.message}
                    </span>
                  )}
                </div>

                <div className="settings-card settings-roots-card">
                  {roots.length === 0 ? (
                    <div className="settings-empty">
                      No folders yet. Add an image folder to start indexing.
                    </div>
                  ) : (
                    roots.map((root) => (
                      <div className="settings-root" key={root.id}>
                        <span
                          className={`root-dot${root.online ? " is-online" : ""}`}
                          aria-label={root.online ? "Online" : "Offline"}
                        />
                        <div className="settings-root-main">
                          <div className="settings-root-name">{basename(root.path)}</div>
                          <div className="settings-root-path" title={root.path}>
                            {root.path}
                          </div>
                        </div>
                        <div className="settings-root-meta">
                          <span>{root.imageCount.toLocaleString("en-US")} images</span>
                          {!root.online && <span className="settings-badge">Offline</span>}
                        </div>
                        <button
                          type="button"
                          className="btn btn-small btn-quiet settings-root-remove"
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
                          <Trash2 size={14} strokeWidth={1.8} />
                          Remove
                        </button>
                      </div>
                    ))
                  )}
                </div>

                <FolderVisibilityTree
                  tree={folderTree}
                  loading={folderTreeLoading}
                  error={folderTreeError}
                  busyKey={folderBusyKey}
                  onToggleHidden={onToggleFolderHidden}
                  onShowAll={onShowAllFolders}
                  onRefresh={onRefreshFolderTree}
                />
              </>
            )}

            {section === "about" && (
              <>
                <div className="settings-section-head">
                  <h3>About</h3>
                  <p>MeirAI Lens is local-first and read-only — your image files are never modified.</p>
                </div>

                <div className="settings-card about-card">
                  <div className="about-brand">
                    <span className="about-mark" aria-hidden="true">
                      <BrandMark size={26} />
                    </span>
                    <div>
                      <div className="about-name">MeirAI Lens</div>
                      <div className="about-version">Version {APP_VERSION}</div>
                    </div>
                  </div>

                  <div className="about-stats">
                    <div className="about-stat">
                      <span>Indexed images</span>
                      <strong>{(status?.totalImages ?? 0).toLocaleString("en-US")}</strong>
                    </div>
                    <div className="about-stat">
                      <span>Folders</span>
                      <strong>{roots.length.toLocaleString("en-US")}</strong>
                    </div>
                    <div className="about-stat">
                      <span>Favorites</span>
                      <strong>{(status?.favoriteCount ?? 0).toLocaleString("en-US")}</strong>
                    </div>
                    <div className="about-stat">
                      <span>Parser version</span>
                      <strong>{status?.parserVersion ?? "—"}</strong>
                    </div>
                  </div>

                  <dl className="about-paths">
                    <div>
                      <dt>Catalog</dt>
                      <dd title={status?.dbPath ?? ""}>{status?.dbPath ?? "—"}</dd>
                    </div>
                    <div>
                      <dt>Thumbnail cache</dt>
                      <dd title={status?.cacheDir ?? ""}>{status?.cacheDir ?? "—"}</dd>
                    </div>
                  </dl>
                </div>
              </>
            )}
          </section>
        </div>
      </div>
    </div>
  );
}
