import { memo, useEffect, useState } from "react";
import { ExternalLink, Eye, EyeOff, FolderOpen, Heart, ImageOff } from "lucide-react";
import type { ImageCard as ImageCardType } from "../types";
import { ensureThumbUrl, peekThumbUrl } from "../api";

export interface CardActions {
  onOpenDetail: (id: number) => void;
  onQuickLook: (id: number) => void;
  onToggleFavorite: (card: ImageCardType) => void;
  onToggleSpoiler: (card: ImageCardType) => void;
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
  revealed: boolean;
  onFocusCard: (id: number) => void;
  onRevealSpoiler: (id: number) => void;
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
  revealed,
  onFocusCard,
  onOpenDetail,
  onQuickLook,
  onToggleFavorite,
  onToggleSpoiler,
  onReveal,
  onOpenExternal,
  onRevealSpoiler,
}: Props) {
  const [src, setSrc] = useState<string | null>(() => peekThumbUrl(card.id));
  const [failed, setFailed] = useState(false);
  const blurred = card.spoiled && !revealed;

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
      aria-label={`${card.filename}${card.favorite ? ", favorite" : ""}${card.spoiled ? ", spoiled" : ""}`}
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
          className={`icon-btn${card.spoiled ? " is-spoiled" : ""}`}
          aria-label={card.spoiled ? "Remove spoiler" : "Spoil image"}
          aria-pressed={card.spoiled}
          title={card.spoiled ? "Remove spoiler" : "Spoil image"}
          tabIndex={-1}
          onClick={(e) => {
            stop(e);
            onToggleSpoiler(card);
          }}
        >
          <EyeOff size={16} strokeWidth={1.8} />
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
        className={`card-image${blurred ? " is-spoiled" : ""}`}
        style={{ height: imageHeight }}
        aria-label={
          blurred ? `Reveal spoiler for ${card.filename}` : `Open details for ${card.filename}`
        }
        title={blurred ? "Spoiler — click to reveal" : card.filename}
        tabIndex={-1}
        onClick={() => {
          if (blurred) {
            onRevealSpoiler(card.id);
            return;
          }
          onOpenDetail(card.id);
        }}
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
        {blurred && (
          <span className="card-spoiler-overlay" aria-hidden="true">
            <EyeOff size={18} strokeWidth={1.8} />
            <span className="card-spoiler-title">Spoiler</span>
            <span className="card-spoiler-hint">Click to reveal</span>
          </span>
        )}
      </button>
    </div>
  );
}

export const ImageCard = memo(ImageCardImpl);
