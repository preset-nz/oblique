import { useChangeGesture } from '@/scene/gestures';
import { useSceneStore } from '@/scene/store';

/**
 * Composition note (composition-note.md): one plain free-text note per
 * project. One undo step per editing session: the gesture opens on the first
 * keystroke (not on focus: a focused box that is never typed in holds nothing,
 * and the canvas swallows the blur when it is clicked) and closes on blur,
 * after 1 s of typing idle, and on unmount (`scene/gestures.ts`).
 */
const IDLE_CLOSE_MS = 1000;

export function NotesPanel() {
  const note = useSceneStore((s) => s.scene.note ?? '');
  const setNote = useSceneStore((s) => s.setNote);
  const gesture = useChangeGesture(IDLE_CLOSE_MS);

  return (
    <textarea
      value={note}
      placeholder="Notes about this piece"
      aria-label="Composition note"
      spellCheck
      onChange={(e) => gesture.change(() => setNote(e.target.value))}
      onBlur={gesture.end}
      className="h-full w-full resize-none rounded border border-neutral-800 bg-neutral-900 p-2 text-sm text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-600 focus:outline-none"
    />
  );
}
