import { describe, expect, it, vi } from 'vitest';
import { encodeFrame } from '@/sidecar/frame';
import { splitExrFrom } from './exrIpc';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

describe("exr_split's answer", () => {
  it('gives each plane its own PNG bytes', () => {
    const frame = encodeFrame(
      {
        width: 4,
        height: 2,
        planes: [
          { plane: 'picture', bytes: 3 },
          { plane: 'depth', bytes: 2 },
        ],
      },
      new Uint8Array([1, 2, 3, 4, 5]),
    );

    expect(splitExrFrom(frame)).toEqual({
      width: 4,
      height: 2,
      planes: [
        { plane: 'picture', png: new Uint8Array([1, 2, 3]) },
        { plane: 'depth', png: new Uint8Array([4, 5]) },
      ],
    });
  });

  it('refuses an answer that is cut short', () => {
    expect(() => splitExrFrom(new Uint8Array([9, 0]))).toThrow('cut short');
  });
});
