import { useSelectionStore } from '@/scene/selection';
import { useSceneStore } from '@/scene/store';
import type { PixelGenerator } from '@/scene/types';
import { type OpDescriptor, opLabel, useOpsCacheStore } from '@/sidecar/opsCache';

/** The ops that can be a generator layer's source: the backend's own `generate` category. */
export function generatorOps(ops: OpDescriptor[]): OpDescriptor[] {
  return ops.filter((op) => op.category === 'generate');
}

/**
 * Layer > Add > <generator> (Epic 30): a page-sized layer of the op `name` on top of the stack,
 * selected, named for the op, with the op's defaults (which Rust holds too). One store action, so
 * one command and one undo step. Returns the new layer's id, or `null` when the sidecar hasn't
 * reported a generator of that name (the menu item is greyed then, so this is a last line).
 */
export function addGeneratorLayer(name: string): string | null {
  const descriptor = generatorOps(useOpsCacheStore.getState().ops).find((op) => op.name === name);
  if (!descriptor) return null;
  const params: PixelGenerator['params'] = {};
  for (const p of descriptor.params) params[p.name] = p.default as number | string | boolean;
  const id = useSceneStore.getState().addGeneratorLayer(name, params, opLabel(descriptor));
  useSelectionStore.getState().selectNode(id);
  return id;
}
