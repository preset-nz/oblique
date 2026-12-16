import type { SceneNode } from '@/scene/types';

/** A node's place in the mask-span structure (layer-list-span-indent.md). */
export type SpanRole = 'head' | 'member' | 'none';

/**
 * Per-node span role, index-aligned with `nodes` (layer-panel order, top first). A mask-terminated
 * span's closing mask node is its `head`, the nodes below it (in its span) are `member`s; nodes
 * above every mask form the trailing non-mask-terminated span and are `none`. Positional only:
 * visibility is deliberately ignored.
 *
 * This is the pure copy of the span walk the compositor makes (`Plan::spans` in `oblique-render`):
 * the panel needs it synchronously while you edit the stack, so it is not asked of Rust over IPC.
 * `spanRoles.test.ts` holds the two equal on the render-parity document.
 */
export function spanRoles(nodes: SceneNode[]): SpanRole[] {
  const roles = new Map<SceneNode, SpanRole>();
  // Walk bottom-up (the array is top first): a span ends at every mask node, which is its last
  // element; whatever is left above the top mask is the trailing span.
  let span: SceneNode[] = [];
  const close = (): void => {
    const last = span[span.length - 1];
    for (const node of span) {
      roles.set(node, last?.output === 'mask' ? (node === last ? 'head' : 'member') : 'none');
    }
    span = [];
  };
  for (const node of [...nodes].reverse()) {
    span.push(node);
    if (node.output === 'mask') close();
  }
  close();
  return nodes.map((node) => roles.get(node) ?? 'none');
}
