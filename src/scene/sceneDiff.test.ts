import { describe, expect, it } from 'vitest';
import { onlyNoteChanged } from './sceneDiff';
import type { Scene } from './types';

describe('onlyNoteChanged', () => {
  const base = {
    id: 's',
    nodes: [],
    cameras: [],
    defaultCameraId: null,
    resolution: 'working',
    documentSize: [10, 10],
  } as unknown as Scene;

  it('is true when only the note differs', () => {
    expect(onlyNoteChanged({ ...base, note: 'a' }, { ...base, note: 'b' })).toBe(true);
    expect(onlyNoteChanged({ ...base, note: 'a' }, base)).toBe(true);
  });

  it('is false when the note is unchanged or anything else changed too', () => {
    expect(onlyNoteChanged(base, { ...base })).toBe(false);
    expect(onlyNoteChanged({ ...base, note: 'a' }, { ...base, note: 'b', nodes: [] })).toBe(false);
  });
});
