const rtf =
  typeof Intl !== "undefined" && "RelativeTimeFormat" in Intl
    ? new Intl.RelativeTimeFormat("en", { numeric: "auto" })
    : null;

/** "1 day ago" style relative time, computed against the current clock. */
export function relativeTime(ms: number, now = Date.now()): string {
  const diffSec = Math.round((ms - now) / 1000);
  const abs = Math.abs(diffSec);
  if (abs < 45) return "just now";
  let unit: Intl.RelativeTimeFormatUnit = "year";
  let divisor = 86400 * 365;
  if (abs < 60) {
    unit = "second";
    divisor = 1;
  } else if (abs < 3600) {
    unit = "minute";
    divisor = 60;
  } else if (abs < 86400) {
    unit = "hour";
    divisor = 3600;
  } else if (abs < 86400 * 30) {
    unit = "day";
    divisor = 86400;
  } else if (abs < 86400 * 365) {
    unit = "month";
    divisor = 86400 * 30;
  }
  const value = Math.trunc(diffSec / divisor);
  if (!rtf) return `${Math.abs(value)} ${unit}${Math.abs(value) === 1 ? "" : "s"} ago`;
  return rtf.format(value, unit);
}

export function fullDate(ms: number): string {
  try {
    return new Date(ms).toLocaleString();
  } catch {
    return new Date(ms).toISOString();
  }
}

export function isoDate(ms: number): string {
  try {
    return new Date(ms).toISOString();
  } catch {
    return String(ms);
  }
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

export function dimensions(w: number | null, h: number | null): string | null {
  if (!w || !h) return null;
  return `${w} × ${h}`;
}

export function basename(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const idx = Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"));
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

/** Split a canonical query into top-level tokens (quotes preserved). */
export function splitQueryTokens(query: string): string[] {
  const tokens: string[] = [];
  let cur = "";
  let inQuotes = false;
  for (let i = 0; i < query.length; i++) {
    const ch = query[i];
    if (ch === "\\" && inQuotes && i + 1 < query.length) {
      cur += ch + query[i + 1];
      i++;
      continue;
    }
    if (ch === '"') {
      inQuotes = !inQuotes;
      cur += ch;
      continue;
    }
    if (!inQuotes && /\s/.test(ch)) {
      if (cur) tokens.push(cur);
      cur = "";
      continue;
    }
    cur += ch;
  }
  if (cur) tokens.push(cur);
  return tokens;
}

/** Remove the first exact token from a canonical query string. */
export function removeQueryToken(query: string, token: string): string {
  const tokens = splitQueryTokens(query);
  const idx = tokens.indexOf(token);
  if (idx >= 0) tokens.splice(idx, 1);
  return tokens.join(" ");
}

/** Quote a value for a field filter, escaping embedded quotes. */
export function quoteValue(value: string): string {
  return `"${value.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
}

/** Append a filter token unless it is already present. */
export function addQueryToken(query: string, token: string): string {
  const tokens = splitQueryTokens(query);
  if (tokens.includes(token)) return query;
  tokens.push(token);
  return tokens.join(" ");
}

/** Human-readable origin labels for the inspector's generated_with row. */
const GENERATOR_LABELS: Record<string, string> = {
  openai: "OpenAI",
  google_gemini: "Google Gemini / Imagen",
  xai: "xAI",
  comfyui: "ComfyUI",
  automatic1111: "Automatic1111",
  invokeai: "InvokeAI",
  novelai: "NovelAI",
  fooocus: "Fooocus",
  unknown_ai_claim: "Unknown AI claim",
  unknown: "Unknown",
};

export function generatorLabel(value: string): string {
  return GENERATOR_LABELS[value] ?? value;
}

export function generatorConfidenceLabel(value: string): string {
  if (!value) return "None";
  return value.charAt(0).toUpperCase() + value.slice(1);
}

/** Format raw metadata for the read-only viewer. */
export function prettyRaw(format: string, text: string): string {
  if (format === "json") {
    try {
      return JSON.stringify(JSON.parse(text), null, 2);
    } catch {
      return text;
    }
  }
  return text;
}

export function commonPrefix(paths: string[]): string {
  if (paths.length === 0) return "";
  const split = paths.map((p) => p.split(/[\\/]/));
  const first = split[0];
  let end = first.length;
  for (const parts of split.slice(1)) {
    let i = 0;
    while (i < end && i < parts.length && parts[i] === first[i]) i++;
    end = i;
  }
  return first.slice(0, end).join("\\");
}
