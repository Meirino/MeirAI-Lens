import { useEffect, useRef, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  EyeOff,
  FolderOpen,
  Heart,
  ImageOff,
  LoaderCircle,
  X,
} from "lucide-react";
import { ensurePreviewUrl, peekPreviewUrl } from "../api";
import type { ImageCard } from "../types";

interface Props {
  card: ImageCard;
  index: number;
  total: number;
  hasPrev: boolean;
  hasNext: boolean;
  prevId: number | null;
  nextId: number | null;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
  onOpenDetail: (id: number) => void;
  onToggleFavorite: (card: ImageCard) => void;
  revealed: boolean;
  onRevealSpoiler: (id: number) => void;
  onReveal: (id: number) => void;
  onOpenExternal: (id: number) => void;
}

export function QuickLook({
  card,
  index,
  total,
  hasPrev,
  hasNext,
  prevId,
  nextId,
  onPrev,
  onNext,
  onClose,
  onOpenDetail,
  onToggleFavorite,
  revealed,
  onRevealSpoiler,
  onReveal,
  onOpenExternal,
}: Props) {
  const blurred = card.spoiled && !revealed;
  const [url, setUrl] = useState<string | null>(() => peekPreviewUrl(card.id));
  const [failed, setFailed] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    rootRef.current?.focus({ preventScroll: true });
  }, []);

  useEffect(() => {
    let alive = true;
    setFailed(false);
    setUrl(peekPreviewUrl(card.id));
    ensurePreviewUrl(card.id)
      .then((u) => {
        if (alive) setUrl(u);
      })
      .catch(() => {
        if (alive) setFailed(true);
      });
    return () => {
      alive = false;
    };
  }, [card.id]);

  // Warm the neighbors so arrow-key browsing feels instant.
  useEffect(() => {
    if (prevId != null) void ensurePreviewUrl(prevId).catch(() => {});
    if (nextId != null) void ensurePreviewUrl(nextId).catch(() => {});
  }, [prevId, nextId]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (e.key === "ArrowLeft" && hasPrev) {
        e.preventDefault();
        onPrev();
      } else if (e.key === "ArrowRight" && hasNext) {
        e.preventDefault();
        onNext();
      } else if (e.key === "Enter") {
        e.preventDefault();
        onOpenDetail(card.id);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [card.id, hasPrev, hasNext, onPrev, onNext, onClose, onOpenDetail]);

  return (
    <div
      ref={rootRef}
      className="overlay quicklook-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={`Quick look: ${card.filename}`}
      tabIndex={-1}
    >
      <div className="quick-toolbar">
        <div className="detail-toolbar-left">
          <button
            type="button"
            className={`icon-btn${card.favorite ? " is-favorite" : ""}`}
            aria-label={card.favorite ? "Remove from favorites" : "Add to favorites"}
            aria-pressed={card.favorite}
            title={card.favorite ? "Remove from favorites" : "Add to favorites"}
            onClick={() => onToggleFavorite(card)}
          >
            <Heart size={17} strokeWidth={1.8} fill={card.favorite ? "currentColor" : "none"} />
          </button>
          <button type="button" className="icon-btn" aria-label="Reveal in File Explorer" title="Reveal in File Explorer" onClick={() => onReveal(card.id)}>
            <FolderOpen size={17} strokeWidth={1.8} />
          </button>
          <button type="button" className="icon-btn" aria-label="Open in default app" title="Open in default app" onClick={() => onOpenExternal(card.id)}>
            <ExternalLink size={16} strokeWidth={1.8} />
          </button>
        </div>
        <div className="quick-toolbar-right">
          <span className="quick-counter" title={card.filename}>
            {index + 1} / {total}
          </span>
          <button type="button" className="icon-btn" aria-label="Close quick look" title="Close (Esc)" onClick={onClose}>
            <X size={19} strokeWidth={1.8} />
          </button>
        </div>
      </div>

      <div className="quick-stage">
        <button
          type="button"
          className={`quick-image-btn${blurred ? " is-spoiled" : ""}`}
          onClick={() => {
            if (blurred) {
              onRevealSpoiler(card.id);
              return;
            }
            onOpenDetail(card.id);
          }}
          title={blurred ? "Reveal spoiler" : "Open details (Enter)"}
          aria-label={blurred ? `Reveal spoiler for ${card.filename}` : undefined}
        >
          {url && !failed ? (
            <img
              src={url}
              alt={card.filename}
              draggable={false}
              onError={() => setFailed(true)}
            />
          ) : failed ? (
            <div className="stage-placeholder">
              <ImageOff size={34} strokeWidth={1.4} />
              <div>Preview unavailable</div>
              <span>The original may be offline or in an unsupported format.</span>
            </div>
          ) : (
            <div className="stage-placeholder">
              <LoaderCircle className="spin" size={28} strokeWidth={1.5} />
              <div>Preparing preview</div>
            </div>
          )}
          {blurred && (
            <span className="spoiler-reveal-overlay" aria-hidden="true">
              <EyeOff size={22} strokeWidth={1.8} />
              <span>Reveal spoiler</span>
            </span>
          )}
        </button>
        <button
          type="button"
          className="stage-nav stage-prev"
          aria-label="Previous image"
          title="Previous (←)"
          disabled={!hasPrev}
          onClick={onPrev}
        >
          <ChevronLeft size={28} strokeWidth={1.6} />
        </button>
        <button
          type="button"
          className="stage-nav stage-next"
          aria-label="Next image"
          title="Next (→)"
          disabled={!hasNext}
          onClick={onNext}
        >
          <ChevronRight size={28} strokeWidth={1.6} />
        </button>
      </div>
      <div className="quick-footer">
        <span className="quick-filename">{card.filename}</span>
        <span className="quick-hint">← → browse · Enter details · Esc close</span>
      </div>
    </div>
  );
}
