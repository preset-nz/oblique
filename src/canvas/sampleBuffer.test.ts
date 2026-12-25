import { describe, expect, it } from 'vitest';
import { averageHex, bufferPixelAt, isInsideDocument, sampleBufferHex } from './sampleBuffer';

function image(
  width: number,
  height: number,
  px: (x: number, y: number) => [number, number, number],
) {
  const data = new Uint8ClampedArray(width * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const [r, g, b] = px(x, y);
      const i = (y * width + x) * 4;
      data[i] = r;
      data[i + 1] = g;
      data[i + 2] = b;
      data[i + 3] = 255;
    }
  }
  return data;
}

describe('averageHex', () => {
  it('returns the colour of a uniform patch, lower-case', () => {
    const data = image(5, 5, () => [0xab, 0xcd, 0xef]);
    expect(averageHex(data, 5, 5, 2, 2)).toBe('#abcdef');
  });

  it('clamps at a corner: out-of-range taps repeat the edge pixel', () => {
    // Corner pixel (0,0) is white, everything else black. Clamped taps hit
    // (0,0) four times (offsets -1/0 in both axes): 4 * 255 / 9 = 113.33 -> 113 = 0x71.
    const data = image(4, 4, (x, y) => (x === 0 && y === 0 ? [255, 255, 255] : [0, 0, 0]));
    expect(averageHex(data, 4, 4, 0, 0)).toBe('#717171');
  });

  it('clamps along an edge', () => {
    // Left column red; sampling (0, 2) taps column 0 six times, column 1 three times.
    const data = image(4, 5, (x) => (x === 0 ? [255, 0, 0] : [0, 0, 0]));
    expect(averageHex(data, 4, 5, 0, 2)).toBe('#aa0000'); // 6 * 255 / 9 = 170
  });

  it('rounds the channel average to nearest', () => {
    // One tap of 255 among nine: 28.33 -> 28 = 0x1c. Two taps of 255: 56.67 -> 57 = 0x39.
    const one = image(3, 3, (x, y) => (x === 1 && y === 1 ? [255, 255, 255] : [0, 0, 0]));
    expect(averageHex(one, 3, 3, 1, 1)).toBe('#1c1c1c');
    const two = image(3, 3, (x, y) => (y === 1 && x < 2 ? [255, 255, 255] : [0, 0, 0]));
    expect(averageHex(two, 3, 3, 1, 1)).toBe('#393939');
  });

  it('ignores alpha', () => {
    const data = image(3, 3, () => [10, 20, 30]);
    for (let i = 3; i < data.length; i += 4) data[i] = 0;
    expect(averageHex(data, 3, 3, 1, 1)).toBe('#0a141e');
  });

  it('samples a single-pixel image', () => {
    expect(
      averageHex(
        image(1, 1, () => [1, 2, 3]),
        1,
        1,
        0,
        0,
      ),
    ).toBe('#010203');
  });
});

describe('isInsideDocument', () => {
  it('is half-open on the far edges', () => {
    expect(isInsideDocument(0, 0, 100, 50)).toBe(true);
    expect(isInsideDocument(99.9, 49.9, 100, 50)).toBe(true);
    expect(isInsideDocument(100, 10, 100, 50)).toBe(false);
    expect(isInsideDocument(-0.1, 10, 100, 50)).toBe(false);
    expect(isInsideDocument(10, 50, 100, 50)).toBe(false);
  });
});

/**
 * A buffer of `w x h` whose pixel (x, y) is the colour `(x, y, 0)` (so what was read says where),
 * as far as `sampleBufferHex` sees an OffscreenCanvas: a width, a height and a 2D context that
 * answers `getImageData`.
 */
function codedBuffer(w: number, h: number) {
  return {
    width: w,
    height: h,
    getContext: () => ({
      getImageData: (sx: number, sy: number, sw: number, sh: number) => {
        const data = new Uint8ClampedArray(sw * sh * 4);
        for (let y = 0; y < sh; y++) {
          for (let x = 0; x < sw; x++) {
            const i = (y * sw + x) * 4;
            data[i] = sx + x;
            data[i + 1] = sy + y;
            data[i + 3] = 255;
          }
        }
        return { data };
      },
    }),
  } as unknown as OffscreenCanvas;
}

describe('the eyedropper on a frame that is not WORKING sized', () => {
  // a 64 x 40 document
  it('maps a point on a quarter-size frame by width over document width', () => {
    // 16 x 10 frame: document (40, 24) is buffer (10, 6)
    expect(bufferPixelAt(16, 10, 40, 24, 64, 40)).toEqual({ x: 10, y: 6 });
    // the 3x3 average around (10, 6) of a (x, y, 0) gradient is the centre pixel's colour
    expect(sampleBufferHex(codedBuffer(16, 10), 40, 24, 64, 40)).toBe('#0a0600');
  });

  it('maps a point on a full-size frame one to one', () => {
    expect(bufferPixelAt(64, 40, 40, 24, 64, 40)).toEqual({ x: 40, y: 24 });
    expect(sampleBufferHex(codedBuffer(64, 40), 40, 24, 64, 40)).toBe('#281800');
  });

  it('is the same document point whatever the frame size, so a zoom does not move the pick', () => {
    for (const [w, h] of [
      [8, 5],
      [16, 10],
      [32, 20],
      [64, 40],
    ] as const) {
      const at = bufferPixelAt(w, h, 33, 21, 64, 40);
      // the pixel found covers the point, give or take half a frame pixel
      expect(Math.abs((at.x / w) * 64 - 33)).toBeLessThanOrEqual(64 / w / 2);
      expect(Math.abs((at.y / h) * 40 - 21)).toBeLessThanOrEqual(40 / h / 2);
    }
  });

  it('clamps a point on the far edge into the frame, and a point before the near edge', () => {
    expect(bufferPixelAt(16, 10, 64, 40, 64, 40)).toEqual({ x: 15, y: 9 });
    expect(bufferPixelAt(16, 10, -5, -5, 64, 40)).toEqual({ x: 0, y: 0 });
  });

  it('a frame that is a different shape from the document maps each axis by its own ratio', () => {
    // 1 pixel wide per 4 document pixels, 1 per 4 high: rounded frame sizes can differ by a pixel
    expect(bufferPixelAt(17, 10, 32, 20, 66, 40)).toEqual({ x: 8, y: 5 });
  });

  it('has no sample for a document with no size', () => {
    expect(sampleBufferHex(codedBuffer(4, 4), 1, 1, 0, 0)).toBeNull();
  });
});
