import { create } from 'zustand';

/**
 * The picture the viewport shows: the last `frame` Rust composited (Epic 29 story 6), held as an
 * `OffscreenCanvas` at the frame's own size (the document at WORKING). `app/cookFeed.ts` draws
 * each frame into it and the viewport blits it, so pan and zoom only re-blit it and never ask Rust
 * for anything. It is a canvas, not a bitmap, so the eyedropper (`sampleBuffer.ts`) reads it as it
 * always has.
 *
 * Module scope, outside React and the scene, like `scene/cache.ts`: it is pixels, and they change
 * on every cook.
 */
let buffer: OffscreenCanvas | null = null;

interface FrameVersionState {
  /** Bumped when a frame lands: the viewport repaints (a blit) on it. */
  frameVersion: number;
}

export const useFrameVersionStore = create<FrameVersionState>(() => ({ frameVersion: 0 }));

/** The last frame, or `null` before the first one. */
export function getFrameBuffer(): OffscreenCanvas | null {
  return buffer;
}

/**
 * Draws a frame into the buffer, replacing what was there (a transparent pixel stays transparent:
 * the checkerboard is the viewport's). The buffer is made again when the frame's size differs.
 */
export function drawFrame(bitmap: ImageBitmap): void {
  // Not `paintScene`'s `ensureBuffer`: that module reaches the Canvas 2D compositor, which
  // reaches `app/cookFeed.ts`, which imports this file (a cycle).
  if (!buffer || buffer.width !== bitmap.width || buffer.height !== bitmap.height) {
    buffer = new OffscreenCanvas(bitmap.width, bitmap.height);
  }
  const ctx = buffer.getContext('2d');
  if (!ctx) return;
  ctx.clearRect(0, 0, buffer.width, buffer.height);
  ctx.drawImage(bitmap, 0, 0);
  useFrameVersionStore.setState((s) => ({ frameVersion: s.frameVersion + 1 }));
}

/** Test-only: forget the frame. */
export function clearFrame(): void {
  buffer = null;
  useFrameVersionStore.setState((s) => ({ frameVersion: s.frameVersion + 1 }));
}
