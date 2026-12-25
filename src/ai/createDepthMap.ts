import { ModelDeclined, useModelGate } from '@preset.nz/app-kit/models';
import { notify } from '@preset.nz/ux-kit';
import { mkdir, writeFile } from '@tauri-apps/plugin-fs';
import { cookLayerBitmap, cookLayerFull } from '@/app/cookFeed';
import { readBitmap } from '@/canvas/selectShared/payload';
import { besideDir, besideRelativePath, pendingPathFor } from '@/project/besideFiles';
import { tauriImportDeps } from '@/project/import';
import { setPending } from '@/project/pendingFiles';
import { useProjectMetaStore } from '@/project/projectMeta';
import { logicalFrameFor, sameRect } from '@/scene/rasterRect';
import { useSelectionStore } from '@/scene/selection';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import { beginTransaction, endTransaction } from '@/scene/transaction';
import type { SceneNode } from '@/scene/types';
import { isSelectionNode } from '@/scene/types';
import {
  DEPTH_MODEL_ID,
  type DepthBits,
  type DepthOptions,
  type DepthResult,
  depth,
} from './sidecarDepth';
import { ModelMissingError } from './sidecarSegment';

/**
 * Layer > Create Depth Map (Epic 17 story 5, `depth-map.md`). A command that makes a layer, not
 * a modifier: the depth map is content, so it does not follow later edits to the source.
 *
 *  1. The ask-first gate (`ensure`), as Smart Select has it: no network request until Download.
 *  2. The source's full-resolution cooked raster goes to the sidecar; the PNG comes back.
 *  3. The bytes are written to `<project>.depth/<id>.png` as they are, and decoded. In an Untitled
 *     document they are held in memory instead, until the first Save (`pendingFiles.ts`).
 *  4. One undo step adds a `PixelNode` named `<layer> depth` directly above the source, with
 *     the source's 2D transform so it sits over it. The source is not touched.
 *
 * Not in `<project>.baked/`: `writeBakedSidecar` sweeps every file there that is not a locked
 * node's bake, so a depth map kept there would go on the next save.
 */

/** The user-facing name of the model's job: the gate's `for`, in the prompt and Settings. */
export const DEPTH_MAP_FOR = 'Create depth map';

export interface CreateDepthMapDeps {
  /** `useModelGate().ensure`: resolves once the model is installed, rejects `ModelDeclined` on Not now. */
  ensure: (id: string, options?: { for?: string }) => Promise<void>;
  /** The source's cooked raster at full resolution, as RGBA8 bytes. */
  readRaster: (nodeId: string) => Promise<Pick<DepthOptions, 'image' | 'width' | 'height'>>;
  depth: (options: DepthOptions) => Promise<DepthResult>;
  projectPath: () => string | null;
  mkdir: (path: string, options?: { recursive?: boolean }) => Promise<void>;
  writeFile: (path: string, bytes: Uint8Array) => Promise<void>;
  /** Holds a file in memory under a placeholder path (`project/pendingFiles.ts`). */
  keepPending: (path: string, bytes: Uint8Array) => void;
  decode: (bytes: Uint8Array) => Promise<{ width: number; height: number } & sources.Closable>;
  notify: typeof notify;
  newId: () => string;
}

/** Layers a depth map can be made from: anything that cooks, but not a hidden selection shape. */
export function canCreateDepthMap(node: SceneNode | undefined): boolean {
  if (!node) return false;
  if (node.type !== 'pixel' && node.type !== 'vector' && node.type !== 'text') return false;
  return !isSelectionNode(node);
}

async function readRasterFromCooks(nodeId: string) {
  const { scene } = useSceneStore.getState();
  const node = scene.nodes.find((n) => n.id === nodeId);
  // A locked layer's frozen bake is its raster (as export reads it): Rust holds it and says it
  // (waiting for a rehydrate that hasn't finished, or rejecting in words naming the layer);
  // else cook at full size.
  const { bitmap, rect } =
    node?.state === 'locked' ? await cookLayerBitmap(nodeId, 'baked') : await cookLayerFull(nodeId);
  try {
    // The depth layer is placed over the source's logical frame (the page, for text and
    // vector), so a raster that reaches past the page (layer-overflow.md) is cut back to it.
    const frame = node ? logicalFrameFor(node, scene.documentSize) : undefined;
    if (rect && frame && !sameRect(rect, frame)) {
      return readIntoFrame(bitmap, rect, frame);
    }
    return {
      image: readBitmap(bitmap),
      width: bitmap.width,
      height: bitmap.height,
    };
  } finally {
    bitmap.close();
  }
}

/** `bitmap` drawn at `rect` into a picture of the logical `frame`, at full size, as RGBA8 bytes. */
function readIntoFrame(
  bitmap: ImageBitmap,
  rect: { x: number; y: number; w: number; h: number },
  frame: { w: number; h: number },
): { image: Uint8Array; width: number; height: number } {
  const canvas = new OffscreenCanvas(
    Math.max(1, Math.round(frame.w)),
    Math.max(1, Math.round(frame.h)),
  );
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('OffscreenCanvas 2d context unavailable');
  ctx.drawImage(bitmap, rect.x, rect.y, rect.w, rect.h);
  const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
  return {
    image: new Uint8Array(data.buffer, data.byteOffset, data.byteLength),
    width: canvas.width,
    height: canvas.height,
  };
}

export function productionCreateDepthMapDeps(
  ensure: CreateDepthMapDeps['ensure'],
): CreateDepthMapDeps {
  return {
    ensure,
    readRaster: readRasterFromCooks,
    depth: (options) => depth(options),
    projectPath: () => useProjectMetaStore.getState().path,
    mkdir: (path, options) => mkdir(path, options),
    writeFile: (path, bytes) => writeFile(path, bytes),
    keepPending: setPending,
    decode: tauriImportDeps.decode,
    notify,
    newId: () => crypto.randomUUID(),
  };
}

/** The production wiring for the Layer menu: the model gate comes from the hook. */
export function useCreateDepthMap(): (nodeId: string, bits: DepthBits) => Promise<string | null> {
  const { ensure } = useModelGate();
  return (nodeId, bits) => createDepthMap(nodeId, bits, productionCreateDepthMapDeps(ensure));
}

/**
 * Returns the new layer's id, or `null` when nothing was added: no such layer, Not now, or a failure (said with a notification; never thrown).
 *
 * `bits` 16 asks the sidecar for a 16-bit grey PNG (the writer and its tests are in
 * `sidecar/handlers/depth.py`). The menu only asks for 8: the canvas composites at 8 bits, so
 * the extra depth is lost until a `data` layer type (architecture.md, reserved) can carry it,
 * and no menu item is offered before then.
 */
export async function createDepthMap(
  nodeId: string,
  bits: DepthBits,
  deps: CreateDepthMapDeps,
): Promise<string | null> {
  const source = useSceneStore.getState().scene.nodes.find((n) => n.id === nodeId);
  if (!canCreateDepthMap(source)) return null;

  try {
    await deps.ensure(DEPTH_MODEL_ID, { for: DEPTH_MAP_FOR });
  } catch (err) {
    if (!(err instanceof ModelDeclined)) failed(deps, err);
    return null;
  }

  let bitmap: ({ width: number; height: number } & sources.Closable) | null = null;
  let relativePath: string;
  try {
    const raster = await deps.readRaster(nodeId);
    const result = await deps.depth({ ...raster, bits });
    const fileName = `${deps.newId()}.png`;
    const projectPath = deps.projectPath();
    if (projectPath === null) {
      // Untitled: nowhere to write yet. The bytes are held, named by a placeholder path, and the
      // first Save writes them and repoints the layer (`src-tauri/src/document/held.rs`).
      relativePath = pendingPathFor('depth', fileName);
      deps.keepPending(relativePath, result.png);
    } else {
      await deps.mkdir(besideDir(projectPath, 'depth'), { recursive: true });
      await deps.writeFile(`${besideDir(projectPath, 'depth')}/${fileName}`, result.png);
      relativePath = besideRelativePath(projectPath, 'depth', fileName);
    }
    bitmap = await deps.decode(result.png);
  } catch (err) {
    bitmap?.close?.();
    failed(deps, err);
    return null;
  }

  // The scene may have changed while the sidecar worked.
  const store = useSceneStore.getState();
  const index = store.scene.nodes.findIndex((n) => n.id === nodeId);
  const live = store.scene.nodes[index];
  if (!live) {
    bitmap.close?.();
    return null;
  }

  // No await from here to the end: the layer, its position and its bitmap land together, and
  // the gesture makes them one undo step.
  beginTransaction();
  let newId: string;
  try {
    newId = store.addPixelNode({
      sourcePath: relativePath,
      sourceSize: [bitmap.width, bitmap.height],
      label: `${live.label} depth`,
    });
    // `addPixelNode` puts the layer on top of the stack; directly above the source is the
    // source's own index (0 is the top).
    store.reorderNode(newId, index);
    if (live.transform2d) store.setNodeTransform(newId, live.transform2d);
    sources.set(newId, bitmap as ImageBitmap);
    sources.useSourceMissingStore.getState().clear(newId);
  } finally {
    endTransaction();
  }
  useSelectionStore.getState().selectNode(newId);
  return newId;
}

function failed(deps: CreateDepthMapDeps, err: unknown): void {
  if (err instanceof ModelMissingError) {
    deps.notify({
      kind: 'error',
      message: "Depth Anything V2 Small isn't installed",
      description: 'Choose Create Depth Map again to download it.',
    });
    return;
  }
  deps.notify({
    kind: 'error',
    message: "Couldn't create the depth map",
    description: err instanceof Error ? err.message : String(err),
  });
}
