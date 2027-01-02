import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  FolderOpen,
  Heart,
  ImageOff,
  LoaderCircle,
  X,
} from "lucide-react";
import { api, copyText, ensurePreviewUrl, peekPreviewUrl } from "../api";
import type { ImageCard, ImageDetail, RawBlock } from "../types";
import {
  formatBytes,
  fullDate,
  generatorConfidenceLabel,
  generatorLabel,
  isoDate,
  prettyRaw,
  quoteValue,
  relativeTime,
} from "../lib/format";

interface Props {
  card: ImageCard;
  hasPrev: boolean;
  hasNext: boolean;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
  onFilter: (token: string) => void;
  onToggleFavorite: (card: ImageCard) => void;
  revealed: boolean;
  onRevealSpoiler: (id: number) => void;
  onReveal: (id: number) => void;
  onOpenExternal: (id: number) => void;
  onQuickLook: (id: number) => void;
  notify: (message: string, kind?: "ok" | "error") => void;
}

function useCopy(notify: Props["notify"]) {
  const [copied, setCopied] = useState<string | null>(null);
  const copy = useCallback(
    async (label: string, value: string) => {
      const ok = await copyText(value);
      if (ok) {
        setCopied(label);
        notify(`${label} copied`);
        window.setTimeout(() => setCopied((cur) => (cur === label ? null : cur)), 1400);
      } else {
        notify("Could not copy to clipboard", "error");
      }
    },
    [notify],
  );
  return { copied, copy };
}

interface RowProps {
  label: string;
  display: string;
  copyValue?: string;
  title?: string;
  mono?: boolean;
  interactive?: boolean;
  onActivate?: () => void;
  onCopy: () => void;
  copied?: boolean;
  clampable?: boolean;
}

function MetaRow({
  label,
  display,
  title,
  mono,
  interactive,
  onActivate,
  onCopy,
  copied,
  clampable = true,
}: RowProps) {
  const [expanded, setExpanded] = useState(false);
  const long = clampable && (display.length > 96 || display.includes("\n") || display.split("\n").length > 1);
  return (
    <div className="meta-row">
      <div className="meta-label" title={label}>
        {label}
      </div>
      <div className="meta-value-wrap">
        {interactive && onActivate ? (
          <button
            type="button"
            className={`meta-value is-link${mono ? " is-mono" : ""}${expanded ? " is-expanded" : ""}`}
            title={`Filter by ${label}`}
            onClick={onActivate}
          >
            {display}
          </button>
        ) : (
          <span
            className={`meta-value${mono ? " is-mono" : ""}${expanded ? " is-expanded" : ""}${long ? " is-clamped" : ""}`}
            title={title}
          >
            {display}
          </span>
        )}
        {long && (
          <button
            type="button"
            className="meta-more"
            onClick={() => setExpanded((v) => !v)}
          >
            {expanded ? "Show less" : "View more"}
          </button>
        )}
      </div>
      <button
        type="button"
        className="icon-btn meta-copy"
        aria-label={`Copy ${label}`}
        title={`Copy ${label}`}
        onClick={onCopy}
      >
        {copied ? <Check size={14} strokeWidth={2} /> : <Copy size={14} strokeWidth={1.7} />}
      </button>
    </div>
  );
}

function RawViewer({
  id,
  onClose,
  notify,
}: {
  id: number;
  onClose: () => void;
  notify: Props["notify"];
}) {
  const [blocks, setBlocks] = useState<RawBlock[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const { copied, copy } = useCopy(notify);

  useEffect(() => {
    let alive = true;
    setBlocks(null);
    setError(null);
    api
      .rawMetadata(id)
      .then((resp) => {
        if (!alive) return;
        if (resp.error) setError(resp.error);
        setBlocks(resp.blocks);
        setActiveKey(resp.blocks[0]?.key ?? null);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [id]);

  const active = useMemo(() => blocks?.find((b) => b.key === activeKey) ?? blocks?.[0] ?? null, [blocks, activeKey]);
  const text = useMemo(() => (active ? prettyRaw(active.format, active.text) : ""), [active]);

  return (
    <div className="raw-backdrop" role="dialog" aria-modal="true" aria-label="Raw metadata">
      <div className="raw-panel">
        <div className="raw-head">
          <div>
            <div className="eyebrow">Raw metadata</div>
            <div className="raw-title">Embedded values, read from the original file</div>
          </div>
          <div className="raw-head-actions">
            {active && (
              <button
                type="button"
                className="btn btn-quiet"
                onClick={() => copy(`Raw ${active.key}`, active.text)}
              >
                {copied ? <Check size={14} /> : <Copy size={14} />} Copy block
              </button>
            )}
            <button type="button" className="icon-btn" aria-label="Close raw metadata" onClick={onClose}>
              <X size={18} />
            </button>
          </div>
        </div>
        {blocks && blocks.length > 1 && (
          <div className="raw-tabs" role="tablist">
            {blocks.map((b) => (
              <button
                key={b.key}
                type="button"
                role="tab"
                aria-selected={active?.key === b.key}
                className={`raw-tab${active?.key === b.key ? " is-active" : ""}`}
                onClick={() => setActiveKey(b.key)}
              >
                {b.key}
                <span className="raw-tab-meta">{formatBytes(new Blob([b.text]).size)}</span>
              </button>
            ))}
          </div>
        )}
        <div className="raw-body">
          {error && <div className="raw-error">{error}</div>}
          {!blocks && !error && (
            <div className="raw-empty">
              <LoaderCircle className="spin" size={18} /> Reading from file…
            </div>
          )}
          {blocks && blocks.length === 0 && !error && (
            <div className="raw-empty">No text metadata blocks were embedded in this file.</div>
          )}
          {active && <pre className="raw-pre">{text}</pre>}
        </div>
      </div>
    </div>
  );
}

export function DetailOverlay({
  card,
  hasPrev,
  hasNext,
  onPrev,
  onNext,
  onClose,
  onFilter,
  onToggleFavorite,
  revealed,
  onRevealSpoiler,
  onReveal,
  onOpenExternal,
  onQuickLook,
  notify,
}: Props) {
  const blurred = card.spoiled && !revealed;
  const [detail, setDetail] = useState<ImageDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [previewUrl, setPreviewUrl] = useState<string | null>(() => peekPreviewUrl(card.id));
  const [previewError, setPreviewError] = useState(false);
  const [promptExpanded, setPromptExpanded] = useState(false);
  const [rawOpen, setRawOpen] = useState(false);
  const { copied, copy: copyRaw } = useCopy(notify);
  const rootRef = useRef<HTMLDivElement | null>(null);

  // Move keyboard focus into the dialog when it opens; closing is handled by
  // the gallery, which restores focus to the active card.
  useEffect(() => {
    rootRef.current?.focus({ preventScroll: true });
  }, []);

  // Load full metadata + cached medium preview whenever the selected image changes.
  useEffect(() => {
    let alive = true;
    setDetail(null);
    setError(null);
    setPromptExpanded(false);
    setRawOpen(false);
    setPreviewError(false);
    setPreviewUrl(peekPreviewUrl(card.id));
    api
      .detail(card.id)
      .then((resp) => {
        if (!alive) return;
        if (!resp) setError("Image not found in catalog");
        else setDetail(resp);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    ensurePreviewUrl(card.id)
      .then((url) => {
        if (alive) setPreviewUrl(url);
      })
      .catch(() => {
        if (alive) setPreviewError(true);
      });
    return () => {
      alive = false;
    };
  }, [card.id]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        if (rawOpen) setRawOpen(false);
        else onClose();
        return;
      }
      if (rawOpen) return;
      if (e.key === "ArrowLeft" && hasPrev) {
        e.preventDefault();
        onPrev();
      } else if (e.key === "ArrowRight" && hasNext) {
        e.preventDefault();
        onNext();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [rawOpen, hasPrev, hasNext, onPrev, onNext, onClose]);

  const promptLong = !!detail?.prompt && detail.prompt.length > 170;

  const copyField = (label: string, value: string | null | undefined) => {
    if (value == null || value === "") {
      notify(`No ${label} to copy`, "error");
      return;
    }
    void copyRaw(label, value);
  };

  return (
    <div
      ref={rootRef}
      className="overlay detail-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={`Details for ${card.filename}`}
      tabIndex={-1}
    >
      <div className="detail-toolbar">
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
          <button type="button" className="icon-btn" aria-label="Quick look" title="Quick look" onClick={() => onQuickLook(card.id)}>
            <Eye size={17} strokeWidth={1.8} />
          </button>
          <button type="button" className="icon-btn" aria-label="Open in default app" title="Open in default app" onClick={() => onOpenExternal(card.id)}>
            <ExternalLink size={16} strokeWidth={1.8} />
          </button>
        </div>
        <button type="button" className="icon-btn detail-close" aria-label="Close details" title="Close (Esc)" onClick={onClose}>
          <X size={19} strokeWidth={1.8} />
        </button>
      </div>

      <div className="detail-split">
        <section className="detail-stage" aria-label="Image preview">
          {previewUrl && !previewError ? (
            <img
              className={`detail-preview${blurred ? " is-spoiled" : ""}`}
              src={previewUrl}
              alt={detail?.prompt ?? card.filename}
              draggable={false}
              onError={() => setPreviewError(true)}
            />
          ) : previewError ? (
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
            <button
              type="button"
              className="spoiler-reveal-btn"
              aria-label={`Reveal spoiler for ${card.filename}`}
              title="Reveal spoiler temporarily"
              onClick={() => onRevealSpoiler(card.id)}
            >
              <EyeOff size={18} strokeWidth={1.8} />
              <span>Reveal spoiler</span>
            </button>
          )}
          <button
            type="button"
            className="stage-nav stage-prev"
            aria-label="Previous image"
            title="Previous (←)"
            disabled={!hasPrev}
            onClick={onPrev}
          >
            <ChevronLeft size={26} strokeWidth={1.6} />
          </button>
          <button
            type="button"
            className="stage-nav stage-next"
            aria-label="Next image"
            title="Next (→)"
            disabled={!hasNext}
            onClick={onNext}
          >
            <ChevronRight size={26} strokeWidth={1.6} />
          </button>
        </section>

        <aside className="inspector" aria-label="Metadata inspector">
          {error && (
            <div className="inspector-error">
              <div className="gallery-state-title">Could not load details</div>
              <div className="gallery-state-body">{error}</div>
            </div>
          )}
          {!detail && !error && (
            <div className="inspector-skeleton" aria-hidden="true">
              <div className="sk sk-title" />
              <div className="sk sk-line" />
              <div className="sk sk-line short" />
              <div className="sk sk-gap" />
              {Array.from({ length: 8 }).map((_, i) => (
                <div className="sk sk-row" key={i} />
              ))}
            </div>
          )}
          {detail && (
            <>
              <div className="inspector-top">
                {detail.prompt ? (
                  <h2 className={`prompt-headline${promptExpanded ? " is-expanded" : ""}`}>
                    {detail.prompt}
                  </h2>
                ) : (
                  <h2 className="prompt-headline is-empty">No prompt found</h2>
                )}
                <div className="headline-actions">
                  {promptLong && (
                    <button
                      type="button"
                      className="text-btn"
                      onClick={() => setPromptExpanded((v) => !v)}
                    >
                      {promptExpanded ? "Show less" : "View more"}
                    </button>
                  )}
                </div>
                <div className="primary-actions">
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!detail.prompt}
                    onClick={() => copyField("Prompt", detail.prompt)}
                  >
                    {copied === "Prompt" ? <Check size={15} /> : <Copy size={15} />}
                    Copy prompt
                  </button>
                  <button type="button" className="btn" onClick={() => setRawOpen(true)}>
                    {"</>"} View raw
                  </button>
                </div>
              </div>

              <div className="meta-list">
                {detail.negativePrompt && (
                  <MetaRow
                    label="negative_prompt"
                    display={detail.negativePrompt}
                    onCopy={() => copyField("negative prompt", detail.negativePrompt)}
                    copied={copied === "negative prompt"}
                  />
                )}
                {detail.model && (
                  <MetaRow
                    label="model"
                    display={detail.model}
                    interactive
                    onActivate={() => onFilter(`model:${quoteValue(detail.model!)}`)}
                    onCopy={() => copyField("model", detail.model)}
                    copied={copied === "model"}
                  />
                )}
                {detail.modelHash && (
                  <MetaRow
                    label="model_hash"
                    display={detail.modelHash}
                    mono
                    onCopy={() => copyField("model hash", detail.modelHash)}
                    copied={copied === "model hash"}
                  />
                )}
                {detail.source && (
                  <MetaRow
                    label="source"
                    display={detail.source}
                    interactive
                    onActivate={() => onFilter(`source:${quoteValue(detail.source!)}`)}
                    onCopy={() => copyField("source", detail.source)}
                    copied={copied === "source"}
                  />
                )}
                {detail.generator && (
                  <MetaRow
                    label="generated_with"
                    display={`${generatorLabel(detail.generator)} · ${generatorConfidenceLabel(
                      detail.generatorConfidence,
                    )}`}
                    title={`Confidence: ${detail.generatorConfidence} · Evidence: ${
                      detail.generatorEvidence || "none"
                    }`}
                    onCopy={() => copyField("generator", detail.generator)}
                    copied={copied === "generator"}
                    clampable={false}
                  />
                )}
                {detail.sampler && (
                  <MetaRow
                    label="sampler"
                    display={detail.sampler}
                    interactive
                    onActivate={() => onFilter(`sampler:${quoteValue(detail.sampler!)}`)}
                    onCopy={() => copyField("sampler", detail.sampler)}
                    copied={copied === "sampler"}
                  />
                )}
                {detail.scheduler && (
                  <MetaRow
                    label="scheduler"
                    display={detail.scheduler}
                    interactive
                    onActivate={() => onFilter(`scheduler:${quoteValue(detail.scheduler!)}`)}
                    onCopy={() => copyField("scheduler", detail.scheduler)}
                    copied={copied === "scheduler"}
                  />
                )}
                {detail.steps != null && (
                  <MetaRow
                    label="steps"
                    display={String(detail.steps)}
                    interactive
                    onActivate={() => onFilter(`steps:${detail.steps}`)}
                    onCopy={() => copyField("steps", String(detail.steps))}
                    copied={copied === "steps"}
                  />
                )}
                {detail.cfgScale != null && (
                  <MetaRow
                    label="cfg_scale"
                    display={String(detail.cfgScale)}
                    interactive
                    onActivate={() => onFilter(`cfg:${detail.cfgScale}`)}
                    onCopy={() => copyField("CFG scale", String(detail.cfgScale))}
                    copied={copied === "CFG scale"}
                  />
                )}
                {detail.seed && (
                  <MetaRow
                    label="seed"
                    display={detail.seed}
                    mono
                    interactive
                    onActivate={() => onFilter(`seed:${detail.seed}`)}
                    onCopy={() => copyField("seed", detail.seed)}
                    copied={copied === "seed"}
                  />
                )}
                {detail.width != null && (
                  <MetaRow
                    label="width"
                    display={String(detail.width)}
                    interactive
                    onActivate={() => onFilter(`width:${detail.width}`)}
                    onCopy={() => copyField("width", String(detail.width))}
                    copied={copied === "width"}
                  />
                )}
                {detail.height != null && (
                  <MetaRow
                    label="height"
                    display={String(detail.height)}
                    interactive
                    onActivate={() => onFilter(`height:${detail.height}`)}
                    onCopy={() => copyField("height", String(detail.height))}
                    copied={copied === "height"}
                  />
                )}
                {detail.clipSkip != null && (
                  <MetaRow
                    label="clip_skip"
                    display={String(detail.clipSkip)}
                    onCopy={() => copyField("clip skip", String(detail.clipSkip))}
                    copied={copied === "clip skip"}
                  />
                )}
                {detail.vae && (
                  <MetaRow
                    label="vae"
                    display={detail.vae}
                    onCopy={() => copyField("VAE", detail.vae)}
                    copied={copied === "VAE"}
                  />
                )}
                {detail.extras.map((pair) => (
                  <MetaRow
                    key={pair.key}
                    label={pair.key}
                    display={pair.value}
                    onCopy={() => copyField(pair.key, pair.value)}
                    copied={copied === pair.key}
                  />
                ))}
              </div>

              <div className="meta-section-title">File</div>
              <div className="meta-list">
                <MetaRow
                  label="modified"
                  display={relativeTime(detail.mtimeMs)}
                  title={fullDate(detail.mtimeMs)}
                  onCopy={() => copyField("modified time", isoDate(detail.mtimeMs))}
                  copied={copied === "modified time"}
                  clampable={false}
                />
                {detail.createdMs != null && (
                  <MetaRow
                    label="created"
                    display={relativeTime(detail.createdMs)}
                    title={fullDate(detail.createdMs)}
                    onCopy={() => copyField("created time", isoDate(detail.createdMs!))}
                    copied={copied === "created time"}
                    clampable={false}
                  />
                )}
                <MetaRow
                  label="format"
                  display={`${detail.format.toUpperCase()} · ${formatBytes(detail.sizeBytes)}`}
                  onCopy={() => copyField("format", `${detail.format} ${detail.sizeBytes}`)}
                  copied={copied === "format"}
                  clampable={false}
                />
                {detail.folder && (
                  <MetaRow
                    label="folder"
                    display={detail.folder}
                    interactive
                    onActivate={() => onFilter(`folder:${quoteValue(detail.folder)}`)}
                    onCopy={() => copyField("folder", detail.folder)}
                    copied={copied === "folder"}
                  />
                )}
                <MetaRow
                  label="filename"
                  display={detail.filename}
                  interactive
                  onActivate={() => onFilter(`file:${quoteValue(detail.filename)}`)}
                  onCopy={() => copyField("filename", detail.filename)}
                  copied={copied === "filename"}
                />
                <MetaRow
                  label="file_path"
                  display={detail.absPath}
                  mono
                  onCopy={() => copyField("file path", detail.absPath)}
                  copied={copied === "file path"}
                />
                <MetaRow
                  label="id"
                  display={String(detail.id)}
                  mono
                  onCopy={() => copyField("catalog id", String(detail.id))}
                  copied={copied === "catalog id"}
                  clampable={false}
                />
                {detail.missing && (
                  <MetaRow
                    label="status"
                    display="Missing — showing cached metadata"
                    onCopy={() => copyField("status", "missing")}
                    clampable={false}
                  />
                )}
              </div>
            </>
          )}
        </aside>
      </div>

      {rawOpen && <RawViewer id={card.id} onClose={() => setRawOpen(false)} notify={notify} />}
    </div>
  );
}
