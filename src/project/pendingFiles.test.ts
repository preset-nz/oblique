import { beforeEach, describe, expect, it, vi } from 'vitest';

// the cook loop's end of it is `app/cookFeed.ts`'s (its own test holds the frame)
const putPendingFile = vi.hoisted(() => vi.fn(async (_path: string, _bytes: Uint8Array) => {}));
vi.mock('@/app/cookFeed', () => ({ putPendingFile }));

import { clearPending, getPending, isPendingPath, setPending } from './pendingFiles';

beforeEach(() => {
  clearPending();
  putPendingFile.mockClear();
  putPendingFile.mockImplementation(async () => {});
});

describe('setPending', () => {
  it('keeps the bytes for the webview and sends the same bytes to the cook loop', () => {
    const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 1, 2, 3]);
    setPending('pending://depth/x.png', png);
    expect(getPending('pending://depth/x.png')).toBe(png);
    expect(putPendingFile).toHaveBeenCalledWith('pending://depth/x.png', png);
  });

  it('a refused put is logged, not thrown: the layer shows from the webview either way', async () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    putPendingFile.mockRejectedValueOnce('nope');
    setPending('pending://depth/y.png', new Uint8Array([1]));
    await new Promise((r) => setTimeout(r, 0));
    expect(spy).toHaveBeenCalled();
    expect(getPending('pending://depth/y.png')).toBeDefined();
    spy.mockRestore();
  });

  it('knows a placeholder path', () => {
    expect(isPendingPath('pending://depth/x.png')).toBe(true);
    expect(isPendingPath('/a/b.png')).toBe(false);
  });
});
