import { useCallback, useEffect, useRef } from 'react';
import { beginGesture } from './transaction';

/**
 * Gestures that close themselves (Epic 22; triage 22, "Undo stopped working half-way through").
 *
 * Undo is greyed while a rhizome gesture is open (`transaction.ts`), so any begin whose end can
 * be missed leaves it greyed until the next gesture starts. Two shapes cover every place the
 * webview opens a gesture outside `InputNumber` (which captures the pointer and handles cancel):
 *
 * - A change gesture follows the writes, not the focus: it opens on the first change, closes
 *   after a pause, on blur and on unmount. For inputs that fire `change` continuously with no
 *   drag to bracket it (the OS colour picker). Focus alone opens nothing.
 * - A pointer gesture follows the pointer: it closes on any `pointerup` or `pointercancel`
 *   anywhere in the window (a release outside the element, a cancelled touch), and on unmount.
 *
 * Each is a plain function with a hook over it: the hook owns the unmount.
 */

/** How long after its last change a change gesture stays open. */
export const CHANGE_GESTURE_IDLE_MS = 600;

export interface ChangeGesture {
  /** Runs `apply` (the write) inside the gesture, opening it if it isn't open, and restarts the idle timer. */
  change: (apply: () => void) => void;
  /** Closes the gesture if one is open. Call on blur. */
  end: () => void;
}

export function createChangeGesture(idleMs: number = CHANGE_GESTURE_IDLE_MS): ChangeGesture {
  let endStep: (() => void) | null = null;
  let idle: ReturnType<typeof setTimeout> | undefined;
  const end = () => {
    clearTimeout(idle);
    const close = endStep;
    endStep = null;
    close?.();
  };
  const change = (apply: () => void) => {
    endStep ??= beginGesture();
    apply();
    clearTimeout(idle);
    idle = setTimeout(end, idleMs);
  };
  return { change, end };
}

/** A change gesture for one input, closed when the component unmounts. Both functions are stable. */
export function useChangeGesture(idleMs: number = CHANGE_GESTURE_IDLE_MS): ChangeGesture {
  const ref = useRef<ChangeGesture | null>(null);
  ref.current ??= createChangeGesture(idleMs);
  const gesture = ref.current;
  useEffect(() => gesture.end, [gesture]);
  return gesture;
}

/**
 * Opens a gesture that closes on the next `pointerup` or `pointercancel` on the window, or when
 * the returned function is called (once; later calls do nothing). `onEnd` runs just before the
 * step closes, for the caller's own listeners and state.
 */
export function beginPointerGesture(onEnd?: () => void): () => void {
  const endStep = beginGesture();
  let open = true;
  const end = () => {
    if (!open) return;
    open = false;
    window.removeEventListener('pointerup', end);
    window.removeEventListener('pointercancel', end);
    onEnd?.();
    endStep();
  };
  window.addEventListener('pointerup', end);
  window.addEventListener('pointercancel', end);
  return end;
}

/**
 * `beginPointerGesture` for a component: the returned `begin` closes a gesture still open from
 * before, and the component's unmount closes the one in flight. `begin` is stable.
 */
export function usePointerGesture(): (onEnd?: () => void) => void {
  const endRef = useRef<(() => void) | null>(null);
  useEffect(() => () => endRef.current?.(), []);
  return useCallback((onEnd?: () => void) => {
    endRef.current?.();
    endRef.current = beginPointerGesture(onEnd);
  }, []);
}
