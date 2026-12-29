import { describe, expect, it } from 'vitest';
import {
  ASPECT_PRESETS,
  BASE_PRESETS,
  computeDocumentSize,
  DEFAULT_LONG_EDGE,
  describeDocumentSize,
  describeLongEdge,
  longEdgeOf,
  nextDocumentSize,
  resizedToLongEdge,
  turnedSize,
} from './aspect';

describe('longEdgeOf', () => {
  it('returns the larger of the two edges', () => {
    expect(longEdgeOf([800, 600])).toBe(800);
    expect(longEdgeOf([600, 800])).toBe(800);
  });

  it('falls back to the default long edge for an empty document', () => {
    expect(longEdgeOf([0, 0])).toBe(DEFAULT_LONG_EDGE);
    expect(longEdgeOf([-1, 100])).toBe(DEFAULT_LONG_EDGE);
  });
});

describe('computeDocumentSize', () => {
  it('puts the long edge on width for landscape', () => {
    expect(computeDocumentSize(2048, 4 / 3, 'landscape')).toEqual([2048, 1536]);
  });

  it('puts the long edge on height for portrait', () => {
    expect(computeDocumentSize(2048, 4 / 3, 'portrait')).toEqual([1536, 2048]);
  });

  it('1:1 is orientation-invariant', () => {
    expect(computeDocumentSize(1000, 1, 'landscape')).toEqual([1000, 1000]);
    expect(computeDocumentSize(1000, 1, 'portrait')).toEqual([1000, 1000]);
  });

  it('every preset produces a positive integer size', () => {
    for (const preset of ASPECT_PRESETS) {
      for (const orientation of ['landscape', 'portrait'] as const) {
        const [w, h] = computeDocumentSize(2048, preset.ratio, orientation);
        expect(Number.isInteger(w)).toBe(true);
        expect(Number.isInteger(h)).toBe(true);
        expect(w).toBeGreaterThan(0);
        expect(h).toBeGreaterThan(0);
      }
    }
  });
});

describe('nextDocumentSize', () => {
  it('derives the long edge from the current document size', () => {
    const preset = ASPECT_PRESETS.find((p) => p.id === '1:2');
    if (!preset) throw new Error('fixture preset missing');
    expect(nextDocumentSize([800, 600], preset, 'landscape')).toEqual([800, 400]);
  });

  it('uses the default long edge for an empty document', () => {
    const preset = ASPECT_PRESETS.find((p) => p.id === '1:1');
    if (!preset) throw new Error('fixture preset missing');
    expect(nextDocumentSize([0, 0], preset, 'landscape')).toEqual([
      DEFAULT_LONG_EDGE,
      DEFAULT_LONG_EDGE,
    ]);
  });
});

describe('describeLongEdge', () => {
  it('identifies an exact base-preset match regardless of orientation', () => {
    expect(describeLongEdge([1920, 1200])).toBe('1080p');
    expect(describeLongEdge([1200, 1920])).toBe('1080p');
    expect(describeLongEdge([3508, 2480])).toBe('a4');
  });

  it('returns null for a long edge no preset uses', () => {
    expect(describeLongEdge([2048, 1536])).toBeNull();
    expect(describeLongEdge([0, 0])).toBeNull();
  });

  it('base preset + aspect round-trips through computeDocumentSize', () => {
    for (const base of BASE_PRESETS) {
      const size = computeDocumentSize(base.longEdge, 4 / 3, 'portrait');
      expect(describeLongEdge(size)).toBe(base.id);
    }
  });
});

describe('widescreen preset', () => {
  it('16:5, half of 16:10, gives 1920x600 at 1080p width', () => {
    const wide = ASPECT_PRESETS.find((p) => p.id === '16:5');
    if (!wide) throw new Error('fixture preset missing');
    expect(computeDocumentSize(1920, wide.ratio, 'landscape')).toEqual([1920, 600]);
    expect(describeDocumentSize([1920, 600]).presetId).toBe('16:5');
  });
});

describe('describeDocumentSize', () => {
  it('identifies an exact preset match and orientation', () => {
    expect(describeDocumentSize([2048, 1536])).toEqual({
      presetId: '4:3',
      orientation: 'landscape',
    });
    expect(describeDocumentSize([1536, 2048])).toEqual({
      presetId: '4:3',
      orientation: 'portrait',
    });
  });

  it('returns no preset for an arbitrary aspect ratio', () => {
    expect(describeDocumentSize([777, 421]).presetId).toBeNull();
  });

  it('returns landscape/null for an empty document', () => {
    expect(describeDocumentSize([0, 0])).toEqual({ presetId: null, orientation: 'landscape' });
  });
});

describe('a page that matches no preset', () => {
  it('keeps its shape when it is turned', () => {
    expect(turnedSize([3000, 1300], 'portrait')).toEqual([1300, 3000]);
    expect(turnedSize([1300, 3000], 'landscape')).toEqual([3000, 1300]);
    expect(turnedSize([3000, 1300], 'landscape')).toEqual([3000, 1300]);
  });

  it('keeps its ratio and orientation on a new longest side', () => {
    expect(resizedToLongEdge([3000, 1500 / 1.25], 1500)).toEqual([1500, 600]);
    expect(resizedToLongEdge([1200, 3000], 1500)).toEqual([600, 1500]);
  });
});

describe('resizedToLongEdge', () => {
  it('applies a preset aspect exactly, whatever the current rounding', () => {
    expect(resizedToLongEdge([3496, 1092], 3840)).toEqual([3840, 1200]);
  });

  it('gives an empty document a square page', () => {
    expect(resizedToLongEdge([0, 0], 1280)).toEqual([1280, 1280]);
  });
});
