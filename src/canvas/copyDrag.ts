import { beginGesture } from '@/scene/transaction';
import type { Point } from './transform2d';

/**
 * Alt-drag on the canvas (triage 14, duplicate-node.md): pressing a layer with Alt held under the
 * move tool duplicates it in place, and the drag moves the copy while the original stays put. The
 * duplicate and the move are one undo step.
 *
 * The step is opened here, synchronously on the press, before the duplicate is asked for: a pixel
 * layer's copy decodes its source first, so the `layer.duplicate` command is sent a moment after
 * the press and must land inside the same gesture as the moves that follow. The step closes once
 * the pointer is up AND the duplicate has settled, whichever comes last, so a quick click-release
 * still leaves the copy in place and the step whole.
 */

export interface CopyDrag {
  /** The pointer moved. Applied to the copy once it exists (the latest position, if it was late). */
  move: (to: Point, suspendSnap: boolean) => void;
  /** The pointer was released or cancelled. The step closes now if the copy is settled, else when it is. */
  end: () => void;
}

export interface CopyDragOptions {
  /** The layer under the press. */
  sourceId: string;
  /** Where the press was (document space): the copy's moves are measured from here. */
  start: Point;
  /** Duplicates the source in place; null when it is gone (`duplicateNode.ts`). */
  duplicate: (sourceId: string) => Promise<string | null>;
  /** The copy exists, inside the open step: select it. Called whether or not the pointer is still down. */
  onCopy: (copyId: string) => void;
  /** The pointer is still down once the copy exists: begin moving it (its id, nothing of the original's). */
  onBegin: (copyId: string) => void;
  /** Move the copy to where the pointer is. */
  onMove: (copyId: string, to: Point, suspendSnap: boolean) => void;
}

export function beginCopyDrag({
  sourceId,
  start,
  duplicate,
  onCopy,
  onBegin,
  onMove,
}: CopyDragOptions): CopyDrag {
  const endStep = beginGesture();
  let copyId: string | null = null;
  let ended = false;
  let settled = false;
  let last = start;
  let lastSuspend = false;

  duplicate(sourceId)
    .then((id) => {
      if (!id) return;
      copyId = id;
      onCopy(id);
      if (ended) return; // released before the copy was ready: it stays where it is
      onBegin(id);
      // catch up with whatever the pointer did while the copy was being made
      if (last.x !== start.x || last.y !== start.y) onMove(id, last, lastSuspend);
    })
    .catch((e: unknown) => console.error('[oblique] alt-drag duplicate failed', e))
    .finally(() => {
      settled = true;
      if (ended) endStep();
    });

  return {
    move: (to, suspendSnap) => {
      if (ended) return;
      last = to;
      lastSuspend = suspendSnap;
      if (copyId) onMove(copyId, to, suspendSnap);
    },
    end: () => {
      ended = true;
      if (settled) endStep();
    },
  };
}
