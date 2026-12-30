"""Print a Phase 0 results.json (real-data benchmark) as compact Markdown tables."""

from __future__ import annotations

import json
import sys
from pathlib import Path


def main(path: str):
    r = json.loads(Path(path).read_text(encoding="utf-8"))
    m = r["metadata"]
    s = r["search"]
    t = r.get("thumbnails") or {}
    print(f"LABEL {r.get('label')} ROOT {r.get('root')}")
    print(f"machine={r['machine']} sqlite={r.get('sqliteVersion')} parser={r.get('parserVersion')} finalMemory={r.get('finalMemory')}")
    print("\n## METADATA")
    print(
        f"files={m['filesSeen']} indexed={m['indexed']} errors={m['errors']} scanSeconds={m['scanSeconds']} "
        f"msPerFile={m['msPerFile']} catalogMb={m['catalogMb']} rows={m['totalRows']} mem={m['memoryAfter']}"
    )
    cov = m["coverage"]
    print("sources", cov["bySource"], "states", cov["byState"], "formats", cov["byFormat"])
    n = max(1, m["filesSeen"])
    for k in ["withPrompt", "withNegativePrompt", "withModel", "withSampler", "withSteps", "withCfg", "withSeed", "withDimensions"]:
        print(f"  {k}: {cov[k]} ({100.0 * cov[k] / n:.2f}%)")

    print("\n## SEARCH (real catalog)")
    print(f"rows={s['rows']} dbMb={s['dbMb']} resultCountCap={s.get('resultCountCap')} caseFolding={s.get('caseFolding')}")
    for c in s["cases"]:
        plus = "+" if c.get("totalCapped") else " "
        print(
            f"  {c['name']:28s} total={c['total']:7d}{plus} returned={c['returned']:3d} "
            f"p50={c['p50Ms']:7.2f} p95={c['p95Ms']:7.2f} max={c['maxMs']:7.2f} err={c['error']}"
        )
    print("explain:")
    for k, v in s.get("explain", {}).items():
        print(f"  {k}: {' | '.join(v)}")

    if t:
        print("\n## THUMBNAILS")
        print(
            f"sample={t.get('sampleSize')} of {r['files']['supportedImages']} images; "
            f"sweepSample={t.get('sweepSampleSize')}; chosenWorkers={t.get('chosenWorkers')}; "
            f"memoryAfterThumbnails={t.get('memoryAfterThumbnails')}"
        )
        rows = list(t.get("sweep", []))
        for name, key in [("full", "full"), ("preview", "preview")]:
            if t.get(key):
                rows.append(dict(t[key], name=name))
        for row in rows:
            print(
                f"  {row.get('name', 'sweep'):7s} workers={row['workers']:2d} images={row['images']:5d} "
                f"elapsed={row['elapsedSeconds']:.2f}s img/s={row['imagesPerSecond']} MB/s={row['sourceMbPerSecond']} "
                f"failed={row['failed']} cacheFiles={row['cacheFiles']} cacheMb={row['cacheMb']} peakWS={row['peakWorkingSetMb']}"
            )


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "bench-out/phase0/fast/results.json")
