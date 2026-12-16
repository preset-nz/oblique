import { beforeEach, describe, expect, it, vi } from 'vitest';

// the Tauri bridge sits behind `cookFeed`: the test stands in for Rust's answers
const feed = vi.hoisted(() => ({
  cookLayerBitmap: vi.fn(),
  cookLayerFull: vi.fn(),
}));
vi.mock('@/app/cookFeed', () => feed);

import { useSceneStore } from '@/scene/store';
import type { PixelNode, Scene } from '@/scene/types';
import { productionCreateDepthMapDeps } from './createDepthMap';

const pixel = (id: string, state: PixelNode['state']): PixelNode => ({
  id,
  label: id,
  type: 'pixel',
  state,
  output: 'image',
  cameraId: null,
  modifiers: [],
  visible: true,
  blendMode: 'normal',
  opacity: 1,
  dirty: { draft: false, working: false },
  sourcePath: `/tmp/${id}.png`,
  sourceSize: [2, 1],
});

const bitmap = () => ({ width: 2, height: 1, close: vi.fn() }) as unknown as ImageBitmap;

// no canvas in node: reading a bitmap's bytes draws it and reads the pixels back
const readback = new Uint8ClampedArray([1, 2, 3, 4, 5, 6, 7, 8]);
vi.stubGlobal(
  'OffscreenCanvas',
  class {
    constructor(
      public width: number,
      public height: number,
    ) {}
    getContext() {
      return {
        drawImage: () => {},
        getImageData: () => ({ data: readback }),
      };
    }
  },
);

beforeEach(() => {
  feed.cookLayerBitmap.mockReset();
  feed.cookLayerFull.mockReset();
  const scene: Scene = {
    id: 's',
    nodes: [pixel('locked', 'locked'), pixel('live', 'active')],
    cameras: [],
    defaultCameraId: null,
    resolution: 'working',
    documentSize: [2, 1],
  };
  useSceneStore.setState({ scene });
});

describe('Create Depth Map reads the raster (what Rust holds, on demand)', () => {
  it("a locked layer's raster is its bake, asked of Rust, and the bitmap is closed after", async () => {
    const baked = bitmap();
    feed.cookLayerBitmap.mockResolvedValueOnce({ bitmap: baked });

    const raster = await productionCreateDepthMapDeps(vi.fn()).readRaster('locked');

    expect(feed.cookLayerBitmap).toHaveBeenCalledWith('locked', 'baked');
    expect(feed.cookLayerFull).not.toHaveBeenCalled();
    expect(Array.from(raster.image)).toEqual(Array.from(readback));
    expect([raster.width, raster.height]).toEqual([2, 1]);
    expect(baked.close).toHaveBeenCalledTimes(1);
  });

  it('an unlocked layer is cooked at full size', async () => {
    feed.cookLayerFull.mockResolvedValueOnce({ bitmap: bitmap() });
    const raster = await productionCreateDepthMapDeps(vi.fn()).readRaster('live');
    expect(feed.cookLayerFull).toHaveBeenCalledWith('live');
    expect(feed.cookLayerBitmap).not.toHaveBeenCalled();
    expect(raster.width).toBe(2);
  });

  it('a bake Rust cannot vouch for rejects, in its words, and nothing is made from it', async () => {
    feed.cookLayerBitmap.mockRejectedValueOnce(new Error('"locked" has no BAKED cook yet'));
    await expect(productionCreateDepthMapDeps(vi.fn()).readRaster('locked')).rejects.toThrow(
      '"locked" has no BAKED cook yet',
    );
  });
});
