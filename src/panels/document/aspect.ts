/** Pure aspect/orientation maths for document setup — no store, no React. */

export type Orientation = 'landscape' | 'portrait';

export interface AspectPreset {
  id: string;
  label: string;
  /** Long-edge : short-edge ratio, always >= 1. */
  ratio: number;
}

export const ASPECT_PRESETS: AspectPreset[] = [
  { id: '1:1', label: '1:1', ratio: 1 },
  { id: '4:3', label: '4:3', ratio: 4 / 3 },
  { id: '16:10', label: '16:10', ratio: 16 / 10 },
  { id: '1:2', label: '1:2', ratio: 2 },
  { id: '16:5', label: '16:5', ratio: 16 / 5 },
];

export interface BasePreset {
  id: string;
  label: string;
  /** Pixel size of the document's longest side. */
  longEdge: number;
}

/** Paper sizes at 300 DPI; video sizes by their standard long edge. */
export const BASE_PRESETS: BasePreset[] = [
  { id: 'a6', label: 'A6', longEdge: 1748 },
  { id: 'a5', label: 'A5', longEdge: 2480 },
  { id: 'a4', label: 'A4', longEdge: 3508 },
  { id: '720p', label: '720p', longEdge: 1280 },
  { id: '1080p', label: '1080p', longEdge: 1920 },
  { id: '4k', label: '4K', longEdge: 3840 },
];

/** Which base preset (by id) matches a document's long edge exactly — for UI display. */
export function describeLongEdge(documentSize: [number, number]): string | null {
  const longEdge = Math.max(documentSize[0], documentSize[1]);
  return BASE_PRESETS.find((p) => p.longEdge === longEdge)?.id ?? null;
}

/** Long-edge pixel size to use for an empty document (no existing size to derive from). */
export const DEFAULT_LONG_EDGE = 2048;

/** The longer of a document size's two edges — falls back to the default for an empty/zero doc. */
export function longEdgeOf(documentSize: [number, number]): number {
  const [w, h] = documentSize;
  if (w <= 0 || h <= 0) return DEFAULT_LONG_EDGE;
  return Math.max(w, h);
}

/**
 * Derive a document size from a long edge, an aspect ratio (long:short,
 * ratio >= 1), and an orientation. Landscape puts the long edge on width;
 * portrait puts it on height. 1:1 (ratio 1) is orientation-invariant.
 */
export function computeDocumentSize(
  longEdge: number,
  ratio: number,
  orientation: Orientation,
): [number, number] {
  const shortEdge = Math.max(1, Math.round(longEdge / ratio));
  const long = Math.max(1, Math.round(longEdge));
  return orientation === 'landscape' ? [long, shortEdge] : [shortEdge, long];
}

/**
 * Next document size when the user picks a new preset/orientation for the
 * *current* document (or an empty one) — derives the long edge from the
 * current size (or the default), per the story ("derive pixel size from
 * the current documentSize's long edge, or a sensible default").
 */
export function nextDocumentSize(
  currentSize: [number, number],
  preset: AspectPreset,
  orientation: Orientation,
): [number, number] {
  return computeDocumentSize(longEdgeOf(currentSize), preset.ratio, orientation);
}

/** The page turned to `orientation`: its edges swap, so a size that matches no preset keeps its shape. */
export function turnedSize(
  currentSize: [number, number],
  orientation: Orientation,
): [number, number] {
  const [w, h] = currentSize;
  if (w <= 0 || h <= 0) return nextDocumentSize(currentSize, ASPECT_PRESETS[0], orientation);
  const long = Math.max(w, h);
  const short = Math.min(w, h);
  return orientation === 'landscape' ? [long, short] : [short, long];
}

/**
 * The page resized to a new longest side. A preset aspect is applied exactly; any other page keeps
 * the ratio it has.
 */
export function resizedToLongEdge(
  currentSize: [number, number],
  longEdge: number,
): [number, number] {
  const { presetId, orientation } = describeDocumentSize(currentSize);
  const preset = ASPECT_PRESETS.find((p) => p.id === presetId);
  const [w, h] = currentSize;
  const own = w > 0 && h > 0 ? Math.max(w, h) / Math.min(w, h) : ASPECT_PRESETS[0].ratio;
  return computeDocumentSize(longEdge, preset?.ratio ?? own, orientation);
}

/** Which preset (by id) and orientation best describe a given document size — for UI display. */
export function describeDocumentSize(documentSize: [number, number]): {
  presetId: string | null;
  orientation: Orientation;
} {
  const [w, h] = documentSize;
  if (w <= 0 || h <= 0) return { presetId: null, orientation: 'landscape' };

  const orientation: Orientation = w >= h ? 'landscape' : 'portrait';
  const ratio = orientation === 'landscape' ? w / h : h / w;

  let bestId: string | null = null;
  let bestDelta = Infinity;
  for (const preset of ASPECT_PRESETS) {
    const delta = Math.abs(preset.ratio - ratio);
    if (delta < bestDelta) {
      bestDelta = delta;
      bestId = preset.id;
    }
  }
  // Loose tolerance — this is a display hint, not a strict match; an
  // arbitrary imported size just shows no highlighted preset.
  return { presetId: bestDelta < 0.02 ? bestId : null, orientation };
}
