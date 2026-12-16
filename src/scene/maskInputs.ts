import { isPixelMaskRef, isPixelNode, type MaskRef, type SceneNode } from '@/scene/types';

type GetRef = (maskId: string) => MaskRef | undefined;
type GetNode = (nodeId: string) => SceneNode | undefined;

// ---------------------------------------------------------------- the driver graph

/**
 * The pixel layers whose cooked raster `node`'s cook reads (layer-as-driver.md, Epic 27): one
 * per modifier masked by a pixel driver, and one per modifier a layer drives, in modifier
 * order, no repeats. Disabled modifiers count:
 * enabling one must not be able to close a cycle, and waiting on a driver a disabled modifier
 * names only costs order.
 */
export function pixelDriversOf(node: SceneNode, getRef: GetRef): string[] {
  const out: string[] = [];
  for (const m of node.modifiers) {
    const ref = m.maskId ? getRef(m.maskId) : undefined;
    if (isPixelMaskRef(ref) && !out.includes(ref.nodeId)) out.push(ref.nodeId);
    if (m.driver && !out.includes(m.driver.nodeId)) out.push(m.driver.nodeId);
  }
  return out;
}

/**
 * Whether `fromId`'s cook reads `targetId`'s cooked raster, directly or through other drivers.
 * A layer depends on itself only through a cycle.
 */
export function dependsOnLayer(
  fromId: string,
  targetId: string,
  getNode: GetNode,
  getRef: GetRef,
): boolean {
  const seen = new Set<string>();
  const stack = [fromId];
  while (stack.length > 0) {
    const node = getNode(stack.pop() as string);
    if (!node) continue;
    for (const driver of pixelDriversOf(node, getRef)) {
      if (driver === targetId) return true;
      if (!seen.has(driver)) {
        seen.add(driver);
        stack.push(driver);
      }
    }
  }
  return false;
}

/**
 * Why `driverId` can't drive a mask on one of `consumerId`'s modifiers, or `null` when it can
 * (layer-as-driver.md: "a layer can't drive a modifier whose output it depends on"). Rust's
 * `mask.attach_layer` refuses the same cases (`driver_refusal` in oblique-model/src/lib.rs); this copy is
 * what the panel shows beside the layer before anything is sent.
 */
export function driverRefusal(
  consumerId: string,
  driverId: string,
  getNode: GetNode,
  getRef: GetRef,
): string | null {
  const driver = getNode(driverId);
  if (!driver || !isPixelNode(driver)) return 'Only a pixel layer can drive a mask.';
  if (driverId === consumerId) return "A layer can't drive a mask on its own modifiers.";
  if (dependsOnLayer(driverId, consumerId, getNode, getRef)) {
    return `“${driver.label}” already takes a mask from this layer, so it can't drive one here.`;
  }
  return null;
}

/**
 * Why `driverId` can't be followed by one of `consumerId`'s modifiers (Epic 27), or `null` when
 * it can: the same cycle check as `driverRefusal`, worded for a driver. Rust's `driver.attach`
 * refuses the same cases (`follow_refusal` in oblique-model/src/lib.rs); this copy is what the panel
 * shows beside the layer before anything is sent.
 */
export function followRefusal(
  consumerId: string,
  driverId: string,
  getNode: GetNode,
  getRef: GetRef,
): string | null {
  const driver = getNode(driverId);
  if (!driver || !isPixelNode(driver)) return 'Only a pixel layer can drive a setting.';
  if (driverId === consumerId) return "A layer can't drive its own modifiers.";
  if (dependsOnLayer(driverId, consumerId, getNode, getRef)) {
    const consumer = getNode(consumerId);
    return `“${driver.label}” already takes its look from “${consumer?.label ?? ''}”, so “${consumer?.label ?? ''}” can't follow it.`;
  }
  return null;
}
