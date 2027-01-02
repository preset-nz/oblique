import type { TransformMove } from '@/scene/store';
import { IDENTITY_TRANSFORM_2D, type SceneNode, type Transform2D } from '@/scene/types';
import { applyMove } from './transform2d';

/**
 * Moving several picked layers as one (layer-groups.md, slice 1): the maths behind the canvas
 * drag and the arrow-key nudge. The single pick leads: it is the one that snaps, and the others
 * follow by the same offset.
 */

/** A layer in a move, and where it was when the move began. */
export interface Mover {
  id: string;
  start: Transform2D;
}

/**
 * The picked layers as a move takes them, in the order picked (the single pick first), or null
 * when one of them is locked: then none move. An id with no layer is left out.
 */
export function movers(nodes: readonly SceneNode[], picked: readonly string[]): Mover[] | null {
  const found = picked.flatMap((id) => nodes.find((n) => n.id === id) ?? []);
  if (found.some((n) => n.state === 'locked')) return null;
  return found.map((n) => ({ id: n.id, start: n.transform2d ?? IDENTITY_TRANSFORM_2D }));
}

/** Where everything goes when the lead has got to `to`. */
export function movedTogether(
  lead: Mover,
  to: Transform2D,
  followers: readonly Mover[],
): TransformMove[] {
  const offset = { x: to.x - lead.start.x, y: to.y - lead.start.y };
  return [
    { id: lead.id, transform2d: to },
    ...followers.map((f) => ({ id: f.id, transform2d: applyMove(f.start, offset) })),
  ];
}
