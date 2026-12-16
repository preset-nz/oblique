import { beforeEach, describe, expect, it, vi } from 'vitest';
import * as cache from './cache';
import { useCacheVersionStore } from './cache';

/** Minimal ImageBitmap-like stub — vitest's node environment has no real ImageBitmap. */
function fakeBitmap(): ImageBitmap {
  return { close: vi.fn() } as unknown as ImageBitmap;
}

beforeEach(() => {
  cache.clearAll();
  useCacheVersionStore.setState({ cacheVersion: 0 });
});

describe('the thumbnail map', () => {
  it('round-trips a thumbnail, and has none for a layer it was not given', () => {
    const bitmap = fakeBitmap();
    cache.setThumb('node-1', bitmap);
    expect(cache.getThumb('node-1')).toBe(bitmap);
    expect(cache.getThumb('node-2')).toBeUndefined();
  });

  it('bumps cacheVersion on write', () => {
    const before = useCacheVersionStore.getState().cacheVersion;
    cache.setThumb('node-1', fakeBitmap());
    expect(useCacheVersionStore.getState().cacheVersion).toBe(before + 1);
  });

  it('closes the thumbnail it replaces', () => {
    const first = fakeBitmap();
    cache.setThumb('node-1', first);
    cache.setThumb('node-1', fakeBitmap());
    expect(first.close).toHaveBeenCalledOnce();
  });

  it('numbers each write, so a newer thumbnail has the higher sequence', () => {
    cache.setThumb('a', fakeBitmap());
    cache.setThumb('b', fakeBitmap());
    expect(cache.getThumbSeq('b') ?? 0).toBeGreaterThan(cache.getThumbSeq('a') ?? 0);
    expect(cache.getThumbSeq('missing')).toBeUndefined();
  });
});

describe('clearNode', () => {
  it('closes the thumbnail and drops it', () => {
    const thumb = fakeBitmap();
    cache.setThumb('node-1', thumb);

    cache.clearNode('node-1');

    expect(thumb.close).toHaveBeenCalledOnce();
    expect(cache.getThumb('node-1')).toBeUndefined();
    expect(cache.getThumbSeq('node-1')).toBeUndefined();
  });

  it('is a no-op for an unknown node, and tolerates bitmaps without a close method', () => {
    expect(() => cache.clearNode('missing')).not.toThrow();
    cache.setThumb('node-1', {} as ImageBitmap);
    expect(() => cache.clearNode('node-1')).not.toThrow();
  });
});

describe('clearAll', () => {
  it('closes and drops every thumbnail', () => {
    const a = fakeBitmap();
    const b = fakeBitmap();
    cache.setThumb('a', a);
    cache.setThumb('b', b);
    cache.clearAll();
    expect(a.close).toHaveBeenCalledOnce();
    expect(b.close).toHaveBeenCalledOnce();
    expect(cache.getThumb('a')).toBeUndefined();
  });
});
