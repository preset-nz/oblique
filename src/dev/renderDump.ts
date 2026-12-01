/**
 * Dev only (Epic 29 story 2, guidance features/29-render-cli/render-crate.md). When the app is
 * started by `just render-parity-dump` (env `OBLIQUE_RENDER_DUMP`, read through Rust's
 * `render_dump_plan`, which answers nothing in a release build), this writes what today's
 * Canvas 2D compositor made of the open document, so the render crate can be held to it:
 *
 * - every visible image and mask node's cooked bitmap, the one `pickBestAvailable` gives at
 *   WORKING (BAKED for a locked node), as raw straight-alpha RGBA, with its raster rect;
 * - the decoded background image, if the document has one;
 * - the composited WORKING buffer (`recompositeBuffer`, the Viewport's own routine), as raw RGBA;
 * - `meta.json`: the scene's view of each node, so the Rust side can check its plan against it.
 *
 * All of it is read in one synchronous run, before anything awaits, so a cook landing between
 * two writes can't pair a layer with a picture it wasn't composited into. The raw files are
 * packed to PNG by `oblique-render`'s `parity_pack` example.
 */
import { invoke } from '@tauri-apps/api/core';
import { computeBufferSize, ensureBuffer, recompositeBuffer } from '@/canvas/paintScene';
import { pickBestAvailable, staleLookupFor } from '@/compositor/composite';
import * as backgroundSource from '@/scene/backgroundSource';
import * as cache from '@/scene/cache';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import type { Resolution, Scene } from '@/scene/types';

interface DumpPlan {
  document: string;
  out: string;
}

const SETTLE_QUIET_MS = 2000;
const SETTLE_TIMEOUT_MS = 180_000;

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

async function write(path: string, bytes: Uint8Array): Promise<void> {
  await invoke('render_dump_write', bytes, { headers: { 'x-path': encodeURIComponent(path) } });
}

/** The nodes the composite draws or clips with, whose cooks must have landed. */
function drawn(scene: Scene) {
  return scene.nodes.filter(
    (n) =>
      n.visible &&
      (n.output === 'image' || n.output === 'mask') &&
      !(n.type === 'pixel' && sources.isSourceMissing(n.id)),
  );
}

/** Waits until every drawn node is clean and the cache has been quiet for a while. */
async function settle(): Promise<void> {
  const started = performance.now();
  let version = cache.useCacheVersionStore.getState().cacheVersion;
  let lastChange = performance.now();
  for (;;) {
    await sleep(250);
    const now = performance.now();
    const v = cache.useCacheVersionStore.getState().cacheVersion;
    if (v !== version) {
      version = v;
      lastChange = now;
    }
    const scene = useSceneStore.getState().scene;
    const dirty = drawn(scene).filter(
      (n) => n.state !== 'locked' && (n.dirty.working || n.dirty.draft),
    );
    if (scene.nodes.length > 0 && dirty.length === 0 && now - lastChange > SETTLE_QUIET_MS) return;
    if (now - started > SETTLE_TIMEOUT_MS) {
      throw new Error(
        `the document never settled; still dirty: ${dirty.map((n) => n.id).join(', ')}`,
      );
    }
  }
}

function imageBytes(bitmap: ImageBitmap): Uint8Array {
  const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('no 2d context to read a bitmap back');
  ctx.drawImage(bitmap, 0, 0);
  const data = ctx.getImageData(0, 0, bitmap.width, bitmap.height).data;
  return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
}

interface Captured {
  files: Map<string, Uint8Array>;
  meta: unknown;
}

/** One synchronous read of everything the dump needs. */
function capture(): Captured {
  const level: Resolution = 'working';
  const scene = useSceneStore.getState().scene;
  const isStale = staleLookupFor(scene);
  const files = new Map<string, Uint8Array>();
  const nodes = scene.nodes.map((n) => {
    const missing = n.type === 'pixel' && sources.isSourceMissing(n.id);
    let best: { level: Resolution; w: number; h: number; rect: unknown; file: string } | null =
      null;
    if (n.visible && (n.output === 'image' || n.output === 'mask') && !missing) {
      const want: Resolution = n.state === 'locked' ? 'baked' : level;
      const picked = pickBestAvailable(n.id, want, cache.get, isStale, cache.getSeq, cache.getRect);
      if (!picked) throw new Error(`layer ${n.id} has nothing cooked at ${want}`);
      if (picked.level !== want) {
        throw new Error(
          `layer ${n.id} drew its ${picked.level} cook, not ${want}: it hadn't settled`,
        );
      }
      const file = `layer_${n.id}.rgba`;
      files.set(file, imageBytes(picked.bitmap));
      best = {
        level: picked.level,
        w: picked.bitmap.width,
        h: picked.bitmap.height,
        rect: picked.rect ?? null,
        file,
      };
    }
    return {
      id: n.id,
      type: n.type,
      visible: n.visible,
      output: n.output,
      state: n.state,
      blendMode: n.blendMode,
      opacity: n.opacity,
      transform2d: n.transform2d ?? null,
      sourceSize: 'sourceSize' in n ? n.sourceSize : null,
      missing,
      best,
    };
  });

  let background: { file: string; w: number; h: number } | null = null;
  if (scene.background?.type === 'image') {
    const bitmap = backgroundSource.get(scene.background.sourcePath);
    if (!bitmap) throw new Error('the image background is not decoded');
    files.set('background.rgba', imageBytes(bitmap));
    background = { file: 'background.rgba', w: bitmap.width, h: bitmap.height };
  }

  // today's composite of exactly this state, by the Viewport's own routine
  const [docW, docH] = scene.documentSize;
  const [bufW, bufH] = computeBufferSize(docW, docH, level);
  const buffer = ensureBuffer(null, bufW, bufH);
  recompositeBuffer(buffer, scene, level);
  const ctx = buffer.getContext('2d');
  if (!ctx) throw new Error('no 2d context on the composite buffer');
  const expected = ctx.getImageData(0, 0, bufW, bufH).data;
  files.set(
    'expected.rgba',
    new Uint8Array(expected.buffer, expected.byteOffset, expected.byteLength),
  );

  return {
    files,
    meta: {
      level,
      documentSize: scene.documentSize,
      background: scene.background ?? null,
      backgroundImage: background,
      nodes,
      expected: { w: bufW, h: bufH, file: 'expected.rgba' },
    },
  };
}

export async function maybeRenderDump(): Promise<void> {
  const text = await invoke<string | null>('render_dump_plan');
  if (!text) return;
  const plan = JSON.parse(text) as DumpPlan;
  let code = 0;
  try {
    await settle();
    const { files, meta } = capture();
    for (const [name, bytes] of files) await write(`${plan.out}/${name}`, bytes);
    await write(`${plan.out}/meta.json`, new TextEncoder().encode(JSON.stringify(meta, null, 1)));
    await write(`${plan.out}/done`, new TextEncoder().encode('ok'));
  } catch (e) {
    code = 1;
    const message = e instanceof Error ? e.message : String(e);
    await write(`${plan.out}/failed.txt`, new TextEncoder().encode(message));
  }
  await invoke('render_dump_exit', { code });
}
