import type { AnchorPoint, Point2D, VectorPath } from './types';

/**
 * Vector paths as `Path2D` commands (vector-node-model.md), for what the webview draws and
 * hit-tests itself: the pen preview, the path editor, the selection outline and the Smart Select
 * outline prompt. A cook's vector raster is Rust's (`oblique_raster::rasterize_vector`), which
 * fills the same command list (`path_commands_for`, the port of `pathCommandsFor`).
 *
 * `pathCommandsFor` is pure and unit-tested; `buildPath2D` needs a DOM.
 */

/** One segment of a flattened path, in the order `Path2D` calls happen. */
export type PathCommand =
  | { op: 'moveTo'; to: Point2D }
  | { op: 'lineTo'; to: Point2D }
  | { op: 'bezierCurveTo'; c1: Point2D; c2: Point2D; to: Point2D }
  | { op: 'closePath' };

/**
 * A corner anchor (no `handleOut`/next anchor's `handleIn`) draws a straight
 * segment; drawing it as a degenerate cubic (control points pinned to the
 * segment's own endpoints) would be equivalent but `lineTo` says exactly
 * what's happening.
 */
function segmentCommand(from: AnchorPoint, to: AnchorPoint): PathCommand {
  const c1 = from.handleOut ?? from.point;
  const c2 = to.handleIn ?? to.point;
  if (!from.handleOut && !to.handleIn) {
    return { op: 'lineTo', to: to.point };
  }
  return { op: 'bezierCurveTo', c1, c2, to: to.point };
}

/** One path's anchors -> ordered `Path2D` commands, honouring `closed`. */
function pathCommandsForOne(path: VectorPath): PathCommand[] {
  const { anchors, closed } = path;
  if (anchors.length === 0) return [];

  const commands: PathCommand[] = [{ op: 'moveTo', to: anchors[0].point }];
  for (let i = 1; i < anchors.length; i++) {
    commands.push(segmentCommand(anchors[i - 1], anchors[i]));
  }
  if (closed && anchors.length > 1) {
    commands.push(segmentCommand(anchors[anchors.length - 1], anchors[0]));
  }
  if (closed) {
    commands.push({ op: 'closePath' });
  }
  return commands;
}

/** All paths -> ordered `Path2D` commands, one flattened list (`moveTo` starts each contour). */
export function pathCommandsFor(paths: VectorPath[]): PathCommand[] {
  return paths.flatMap(pathCommandsForOne);
}

/**
 * Build a `Path2D` from pre-flattened commands, the only DOM-touching step here. Exported so the
 * path editor's hit-test and the outline prompt fill the same shape the commands describe.
 */
export function buildPath2D(commands: PathCommand[]): Path2D {
  const path = new Path2D();
  for (const cmd of commands) {
    switch (cmd.op) {
      case 'moveTo':
        path.moveTo(cmd.to.x, cmd.to.y);
        break;
      case 'lineTo':
        path.lineTo(cmd.to.x, cmd.to.y);
        break;
      case 'bezierCurveTo':
        path.bezierCurveTo(cmd.c1.x, cmd.c1.y, cmd.c2.x, cmd.c2.y, cmd.to.x, cmd.to.y);
        break;
      case 'closePath':
        path.closePath();
        break;
    }
  }
  return path;
}
