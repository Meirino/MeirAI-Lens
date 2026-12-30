import { useEffect, useRef } from "react";
import { LoaderCircle, Trash2 } from "lucide-react";
import type { RootInfo } from "../types";
import { basename } from "../lib/format";

interface Props {
  root: RootInfo;
  removing: boolean;
  error: string | null;
  onCancel: () => void;
  onConfirm: () => void;
}

export function RemoveRootDialog({ root, removing, error, onCancel, onConfirm }: Props) {
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const name = basename(root.path);
  const count = root.imageCount.toLocaleString("en-US");

  useEffect(() => {
    cancelRef.current?.focus();
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !removing) {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
        return;
      }
      if (e.key === "Tab") {
        const focusable = dialogRef.current?.querySelectorAll<HTMLButtonElement>(
          'button:not(:disabled), [href], input:not(:disabled), [tabindex]:not([tabindex="-1"])',
        );
        if (!focusable || focusable.length === 0) return;
        const first = focusable[0];
        const last = focusable[focusable.length - 1];
        if (e.shiftKey && document.activeElement === first) {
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
  }, [removing, onCancel]);

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !removing) onCancel();
      }}
    >
      <div
        ref={dialogRef}
        className="confirm-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="remove-folder-title"
        aria-describedby="remove-folder-desc"
      >
        <div className="confirm-dialog-head">
          <span className="confirm-dialog-icon" aria-hidden="true">
            <Trash2 size={18} strokeWidth={1.8} />
          </span>
          <div>
            <h2 id="remove-folder-title">Remove folder?</h2>
            <p id="remove-folder-desc" className="confirm-dialog-lead">
              Remove <strong>{name}</strong> from MeirAI Lens.
            </p>
          </div>
        </div>

        <div className="confirm-folder-path" title={root.path}>
          {root.path}
        </div>

        <div className="confirm-dialog-note">
          <p>
            This removes <strong>{count} indexed {root.imageCount === 1 ? "image" : "images"}</strong>{" "}
            from the catalog, including their favorites and cached thumbnails.
          </p>
          <p>Your original files on disk are never modified.</p>
          {!root.online && (
            <p>The folder is currently offline; its catalog entries will still be removed.</p>
          )}
        </div>

        {error && (
          <div className="confirm-dialog-error" role="alert">
            {error}
          </div>
        )}

        <div className="confirm-dialog-actions">
          <button
            ref={cancelRef}
            type="button"
            className="btn btn-quiet"
            disabled={removing}
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-danger"
            disabled={removing}
            onClick={onConfirm}
          >
            {removing ? (
              <LoaderCircle className="spin" size={15} strokeWidth={1.8} />
            ) : (
              <Trash2 size={15} strokeWidth={1.8} />
            )}
            {removing ? "Removing…" : "Remove folder"}
          </button>
        </div>
      </div>
    </div>
  );
}
