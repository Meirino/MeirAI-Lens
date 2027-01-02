import { useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Eye,
  EyeOff,
  Folder,
  LoaderCircle,
  RefreshCw,
  Search,
} from "lucide-react";
import type { FolderTreeEntry, RootFolderTree } from "../types";
import { basename } from "../lib/format";

interface TreeNode extends FolderTreeEntry {
  children: TreeNode[];
  totalVisible: number;
  totalHidden: number;
}

interface Props {
  tree: RootFolderTree[] | null;
  loading: boolean;
  error: string | null;
  busyKey: string | null;
  onToggleHidden: (rootId: number, relPath: string, hide: boolean) => void;
  onShowAll: () => void;
  onRefresh: () => void;
}

function buildTree(entries: FolderTreeEntry[]): TreeNode[] {
  const byPath = new Map<string, TreeNode>();
  for (const entry of entries) {
    byPath.set(entry.relPath, {
      ...entry,
      children: [],
      totalVisible: entry.visibleImages,
      totalHidden: entry.hiddenImages,
    });
  }
  const roots: TreeNode[] = [];
  for (const entry of entries) {
    const node = byPath.get(entry.relPath)!;
    const slash = entry.relPath.lastIndexOf("/");
    const parentPath = slash >= 0 ? entry.relPath.slice(0, slash) : "";
    const parent = parentPath ? byPath.get(parentPath) : undefined;
    if (parent) parent.children.push(node);
    else roots.push(node);
  }
  const rollup = (node: TreeNode) => {
    node.children.sort((a, b) => a.name.localeCompare(b.name));
    for (const child of node.children) rollup(child);
    node.totalVisible += node.children.reduce((sum, child) => sum + child.totalVisible, 0);
    node.totalHidden += node.children.reduce((sum, child) => sum + child.totalHidden, 0);
  };
  roots.sort((a, b) => a.name.localeCompare(b.name));
  for (const root of roots) rollup(root);
  return roots;
}

function filterTree(nodes: TreeNode[], query: string): TreeNode[] {
  const q = query.trim().toLowerCase();
  if (!q) return nodes;
  const walk = (node: TreeNode): TreeNode | null => {
    const selfMatch =
      node.name.toLowerCase().includes(q) || node.relPath.toLowerCase().includes(q);
    const children = node.children
      .map(walk)
      .filter((child): child is TreeNode => child !== null);
    if (!selfMatch && children.length === 0) return null;
    return { ...node, children: selfMatch ? node.children : children };
  };
  return nodes
    .map(walk)
    .filter((node): node is TreeNode => node !== null);
}

function FolderNodeRow({
  node,
  depth,
  rootId,
  expanded,
  busyKey,
  forceExpanded,
  onToggleExpand,
  onToggleHidden,
}: {
  node: TreeNode;
  depth: number;
  rootId: number;
  expanded: Set<string>;
  busyKey: string | null;
  forceExpanded: boolean;
  onToggleExpand: (key: string) => void;
  onToggleHidden: (rootId: number, relPath: string, hide: boolean) => void;
}) {
  const key = `${rootId}|${node.relPath}`;
  const hasChildren = node.children.length > 0;
  const isOpen = forceExpanded || expanded.has(key);
  const busy = busyKey !== null;
  const rowBusy = busyKey === key;
  const toggleDisabled = busy || node.inheritedHidden;
  const toggleLabel = node.inheritedHidden
    ? `Hidden by a parent folder: ${node.relPath}`
    : node.directHidden
      ? `Show folder ${node.relPath}`
      : `Hide folder ${node.relPath}`;

  return (
    <>
      <div
        className={`folder-node${node.effectiveHidden ? " is-hidden" : ""}${
          node.inheritedHidden ? " is-inherited" : ""
        }`}
        style={{ paddingLeft: 8 + depth * 16 }}
        title={node.relPath}
      >
        {hasChildren ? (
          <button
            type="button"
            className="folder-expand"
            aria-label={isOpen ? `Collapse ${node.relPath}` : `Expand ${node.relPath}`}
            aria-expanded={isOpen}
            onClick={() => onToggleExpand(key)}
          >
            {isOpen ? (
              <ChevronDown size={14} strokeWidth={1.9} />
            ) : (
              <ChevronRight size={14} strokeWidth={1.9} />
            )}
          </button>
        ) : (
          <span className="folder-expand-spacer" aria-hidden="true" />
        )}
        <Folder size={14} strokeWidth={1.7} className="folder-node-icon" />
        <span className="folder-node-name">{node.name}</span>
        <span className="folder-node-counts">
          {node.totalVisible.toLocaleString("en-US")} visible
          {node.totalHidden > 0 ? ` · ${node.totalHidden.toLocaleString("en-US")} hidden` : ""}
        </span>
        {node.inheritedHidden && <span className="folder-node-tag">Hidden by parent</span>}
        <button
          type="button"
          className={`folder-eye${node.directHidden ? " is-active" : ""}`}
          aria-label={toggleLabel}
          aria-pressed={node.directHidden}
          title={toggleLabel}
          disabled={toggleDisabled}
          onClick={() => onToggleHidden(rootId, node.relPath, !node.directHidden)}
        >
          {rowBusy ? (
            <LoaderCircle className="spin" size={14} strokeWidth={1.8} />
          ) : node.effectiveHidden ? (
            <EyeOff size={14} strokeWidth={1.8} />
          ) : (
            <Eye size={14} strokeWidth={1.8} />
          )}
        </button>
      </div>
      {hasChildren &&
        isOpen &&
        node.children.map((child) => (
          <FolderNodeRow
            key={child.relPath}
            node={child}
            depth={depth + 1}
            rootId={rootId}
            expanded={expanded}
            busyKey={busyKey}
            forceExpanded={forceExpanded}
            onToggleExpand={onToggleExpand}
            onToggleHidden={onToggleHidden}
          />
        ))}
    </>
  );
}

export function FolderVisibilityTree({
  tree,
  loading,
  error,
  busyKey,
  onToggleHidden,
  onShowAll,
  onRefresh,
}: Props) {
  const [query, setQuery] = useState("");
  const [expandedRoots, setExpandedRoots] = useState<Set<number>>(new Set());
  const [expandedNodes, setExpandedNodes] = useState<Set<string>>(new Set());

  const roots = useMemo(
    () =>
      (tree ?? []).map((root) => ({
        ...root,
        nodes: buildTree(root.folders),
      })),
    [tree],
  );
  const hiddenRuleCount = roots.reduce((sum, root) => sum + root.hiddenRules.length, 0);
  const hiddenImageCount = roots.reduce((sum, root) => sum + root.hiddenImages, 0);
  const searchActive = query.trim().length > 0;

  const toggleRoot = (rootId: number) => {
    setExpandedRoots((prev) => {
      const next = new Set(prev);
      if (next.has(rootId)) next.delete(rootId);
      else next.add(rootId);
      return next;
    });
  };

  const toggleNode = (key: string) => {
    setExpandedNodes((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  if (loading && !tree) {
    return (
      <div className="settings-card folder-tree-card">
        <div className="folder-tree-state">
          <LoaderCircle className="spin" size={16} strokeWidth={1.7} /> Loading subfolders…
        </div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="settings-card folder-tree-card">
        <div className="folder-tree-state is-error" role="alert">
          Could not load subfolders: {error}
        </div>
        <div className="folder-tree-actions">
          <button type="button" className="btn btn-small" onClick={onRefresh}>
            <RefreshCw size={14} strokeWidth={1.8} /> Retry
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="settings-card folder-tree-card">
      <div className="folder-tree-head">
        <div>
          <div className="settings-row-title">Subfolder visibility</div>
          <div className="settings-row-desc">
            Hide subfolders from the gallery, search and Favorites without removing them.
            Files stay indexed and cached so unhiding is instant.
          </div>
        </div>
        <button
          type="button"
          className="btn btn-small btn-quiet"
          title="Refresh subfolders"
          aria-label="Refresh subfolders"
          disabled={loading || busyKey !== null}
          onClick={onRefresh}
        >
          <RefreshCw className={loading ? "spin" : undefined} size={14} strokeWidth={1.8} />
        </button>
      </div>

      <div className="folder-tree-toolbar">
        <div className="folder-tree-search">
          <Search size={14} strokeWidth={1.8} aria-hidden="true" />
          <input
            type="search"
            value={query}
            placeholder="Filter subfolders…"
            aria-label="Filter subfolders"
            spellCheck={false}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
        <span className="folder-tree-summary">
          {hiddenRuleCount} {hiddenRuleCount === 1 ? "subfolder" : "subfolders"} hidden ·{" "}
          {hiddenImageCount.toLocaleString("en-US")} images hidden
        </span>
        <button
          type="button"
          className="btn btn-small"
          disabled={hiddenRuleCount === 0 || busyKey !== null}
          title="Show all hidden subfolders"
          onClick={onShowAll}
        >
          Show all
        </button>
      </div>

      {roots.length === 0 ? (
        <div className="folder-tree-state">No folders yet.</div>
      ) : (
        <div className="folder-tree-list">
          {roots.map((root) => {
            const filtered = filterTree(root.nodes, query);
            const open = searchActive || expandedRoots.has(root.rootId);
            return (
              <div className="folder-tree-root" key={root.rootId}>
                <div className="folder-tree-root-row" title={root.rootPath}>
                  <button
                    type="button"
                    className="folder-expand"
                    aria-label={
                      open ? `Collapse ${basename(root.rootPath)}` : `Expand ${basename(root.rootPath)}`
                    }
                    aria-expanded={open}
                    onClick={() => toggleRoot(root.rootId)}
                  >
                    {open ? (
                      <ChevronDown size={14} strokeWidth={1.9} />
                    ) : (
                      <ChevronRight size={14} strokeWidth={1.9} />
                    )}
                  </button>
                  <span className="folder-tree-root-name">{basename(root.rootPath)}</span>
                  {!root.online && <span className="settings-badge">Offline</span>}
                  <span className="folder-tree-root-counts">
                    {root.visibleImages.toLocaleString("en-US")} visible
                    {root.hiddenImages > 0
                      ? ` · ${root.hiddenImages.toLocaleString("en-US")} hidden`
                      : ""}
                  </span>
                </div>
                {open && (
                  <div className="folder-tree-children">
                    {filtered.length === 0 ? (
                      <div className="folder-tree-state is-compact">
                        {searchActive ? "No matching subfolders." : "No subfolders with images."}
                      </div>
                    ) : (
                      filtered.map((node) => (
                        <FolderNodeRow
                          key={node.relPath}
                          node={node}
                          depth={0}
                          rootId={root.rootId}
                          expanded={expandedNodes}
                          busyKey={busyKey}
                          forceExpanded={searchActive}
                          onToggleExpand={toggleNode}
                          onToggleHidden={onToggleHidden}
                        />
                      ))
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
