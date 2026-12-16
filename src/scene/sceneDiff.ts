import type { Scene } from './types';

/**
 * The composition note (composition-note.md) never affects pixels; skip the
 * recomposite when it's the only top-level scene field that changed, so
 * typing in the Notes tab doesn't repaint the canvas on every keystroke.
 */
export function onlyNoteChanged(a: Scene, b: Scene): boolean {
  if (a.note === b.note) return false;
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  for (const key of keys) {
    if (key === 'note') continue;
    if (a[key as keyof Scene] !== b[key as keyof Scene]) return false;
  }
  return true;
}
