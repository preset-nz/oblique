import { pickedIds, useSelectionStore } from '@/scene/selection';
import { useSceneStore } from '@/scene/store';
import { useTextGeometryStore } from '@/scene/textGeometryCache';
import { nodeWorldCorners } from './hitTest';

/** Same outline colour as `TransformBox`. */
const OUTLINE = '#38bdf8';

/**
 * With several layers picked, a thin outline around each of them, so the canvas shows what a
 * drag takes (layer-groups.md, slice 1). One picked layer has its own overlay and gets none.
 * Not interactive.
 */
export function PickedOutlines({ viewScale }: { viewScale: number }) {
  const selection = useSelectionStore((s) => s.selection);
  const also = useSelectionStore((s) => s.also);
  const scene = useSceneStore((s) => s.scene);
  useTextGeometryStore((s) => s.version); // a text layer has no corners until its geometry lands
  if (also.length === 0) return null;
  return (
    <g data-testid="picked-outlines" pointerEvents="none">
      {pickedIds(selection, also).map((id) => {
        const node = scene.nodes.find((n) => n.id === id);
        const corners = node && nodeWorldCorners(scene, node);
        if (!corners) return null;
        return (
          <polygon
            key={id}
            data-layer={id}
            points={corners.map((p) => `${p.x},${p.y}`).join(' ')}
            fill="none"
            stroke={OUTLINE}
            strokeWidth={1 / Math.max(viewScale, 0.0001)}
          />
        );
      })}
    </g>
  );
}
