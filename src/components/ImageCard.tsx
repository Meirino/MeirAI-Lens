import { memo, useEffect, useState } from "react";
import { ExternalLink, Eye, FolderOpen, Heart, ImageOff } from "lucide-react";
import type { ImageCard as ImageCardType } from "../types";
import { ensureThumbUrl, peekThumbUrl } from "../api";

export interface CardActions {
  onOpenDetail: (id: number) => void;
  onQuickLook: (id: number) => void;
  onToggleFavorite: (card: ImageCardType) => void;
  onReveal: (id: number) => void;
  onOpenExternal: (id: number) => void;
}

interface Props extends CardActions {
  card: ImageCardType;
  x: number;
  y: number;
  width: number;
  imageHeight: number;
  actionHeight: number;
  tabStop: boolean;
  active: boolean;
  onFocusCard: (id: number) => void;
}

function ImageCardImpl({
  card,
  x,
  y,
  width,
  imageHeight,
  actionHeight,
  tabStop,
  active,
  onFocusCard,
  onOpenDetail,
  onQuickLook,
  onToggleFavorite,
  onReveal,
  onOpenExternal,
}: Props) {
  const [src, setSrc] = useState<string | null>(() => peekThumbUrl(card.id));
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let alive = true;
    if (!src) {
      ensureThumbUrl(card.id)
        .then((url) => {
          if (alive) setSrc(url);
        })
        .catch(() => {
          if (alive) setFailed(true);
        });
    }
    return () => {
      alive = false;
    };
  }, [card.id, src]);

  const stop = (e: React.MouseEvent) => {
    e.stopPropagation();
  };

  return (
    <div
      className={`card${active ? " is-active" : ""}`}
      role="gridcell"
      aria-label={`${card.filename}${card.favorite ? ", favorite" : ""}`}
      aria-selected={active}
      data-card-id={card.id}
      tabIndex={tabStop ? 0 : -1}
      onFocus={() => onFocusCard(card.id)}
      style={{
        width,
        height: actionHeight + imageHeight,
        transform: `translate3d(${x}px, ${y}px, 0)`,
      }}
    >
      <div className="card-actions" style={{ height: actionHeight }}>
        <button
          type="button"
          className={`icon-btn${card.favorite ? " is-favorite" : ""}`}
          aria-label={card.favorite ? "Remove from favorites" : "Add to favorites"}
          aria-pressed={card.favorite}
          title={card.favorite ? "Remove from favorites (F)" : "Add to favorites (F)"}
          tabIndex={-1}
          onClick={(e) => {
            stop(e);
            onToggleFavorite(card);
          }}
        >
          <Heart size={16} strokeWidth={1.8} fill={card.favorite ? "currentColor" : "none"} />
        </button>
        <button
          type="button"
          className="icon-btn"
          aria-label="Reveal in File Explorer"
          title="Reveal in File Explorer"
          tabIndex={-1}
          onClick={(e) => {
            stop(e);
            onReveal(card.id);
          }}
        >
          <FolderOpen size={16} strokeWidth={1.8} />
        </button>
        <button
          type="button"
          className="icon-btn"
          aria-label="Quick look"
          title="Quick look (Space)"
          tabIndex={-1}
          onClick={(e) => {
            stop(e);
            onQuickLook(card.id);
          }}
        >
          <Eye size={16} strokeWidth={1.8} />
        </button>
        <button
          type="button"
          className="icon-btn"
          aria-label="Open in default app"
          title="Open in default app"
          tabIndex={-1}
          onClick={(e) => {
            stop(e);
            onOpenExternal(card.id);
          }}
        >
          <ExternalLink size={15} strokeWidth={1.8} />
        </button>
      </div>
      <button
        type="button"
        className="card-image"
        style={{ height: imageHeight }}
        aria-label={`Open details for ${card.filename}`}
        title={card.filename}
        tabIndex={-1}
        onClick={() => onOpenDetail(card.id)}
      >
        {src && !failed ? (
          <img
            src={src}
            alt=""
            draggable={false}
            decoding="async"
            onError={() => setFailed(true)}
          />
        ) : failed ? (
          <span className="card-placeholder">
            <ImageOff size={22} strokeWidth={1.5} />
          </span>
        ) : (
          <span className="card-skeleton" aria-hidden="true" />
        )}
      </button>
    </div>
  );
}

export const ImageCard = memo(ImageCardImpl);
