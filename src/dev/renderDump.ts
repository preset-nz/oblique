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
 *
 * Epic 29 story 3 (`features/29-render-cli/raster-crate.md`) adds the rasterisers: while the
 * document cooks, the four injected in `CookDeps` (`rasterizeVector`, `rasterizeText`,
 * `rasterizeVectorMask`, `rasterizePixelMask`) are wrapped so every distinct call writes its
 * arguments (JSON) and the bytes it gave to `<out>/raster/`, for `oblique-raster`'s
 * `raster_pack` example and parity test. The wrappers go in when this module loads, ahead of the
 * plan's answer, so the first cook can't slip past them; with no plan they are switched off again.
 */
import { invoke } from '@tauri-apps/api/core';
import { computeBufferSize, ensureBuffer, recompositeBuffer } from '@/canvas/paintScene';
import { pickBestAvailable, staleLookupFor } from '@/compositor/composite';
import { type CookDeps, productionCookDeps, productionFullResCookDeps } from '@/cook/cook';
import * as backgroundSource from '@/scene/backgroundSource';
import * as cache from '@/scene/cache';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import { isPixelMaskRef, isTextNode, type Resolution, type Scene } from '@/scene/types';

interface DumpPlan {
  document: string;
  out: string;
}

const SETTLE_QUIET_MS = 2000;
const SETTLE_TIMEOUT_MS = 180_000;

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

// ---------------------------------------------------------------- the rasterisers' calls

type CallKind = 'vector' | 'text' | 'vectorMask' | 'pixelMask';

interface RasterCall {
  kind: CallKind;
  args: Record<string, unknown>;
  /** What the call gave: RGBA8 for a vector or text layer, one byte per pixel for a mask. */
  output: { type: 'rgba' | 'plane'; w: number; h: number; bytes: Uint8Array };
  /** A pixel mask's driver raster (straight RGBA8 as the canvas read it), if it had one. */
  raster?: { w: number; h: number; hash: string; bytes: Uint8Array };
}

const calls = new Map<string, RasterCall>();
const recordErrors: string[] = [];
let recording = true;

function fnv1a(bytes: Uint8Array): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < bytes.length; i++) {
    h ^= bytes[i];
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return `${h.toString(16).padStart(8, '0')}-${bytes.length}`;
}

const bitmapBytes = new WeakMap<ImageBitmap, Uint8Array>();

function rasterBytes(bitmap: ImageBitmap): Uint8Array {
  let bytes = bitmapBytes.get(bitmap);
  if (!bytes) {
    bytes = imageBytes(bitmap);
    bitmapBytes.set(bitmap, bytes);
  }
  return bytes;
}

function record(
  kind: CallKind,
  args: Record<string, unknown>,
  output: RasterCall['output'],
  raster?: ImageBitmap,
): void {
  if (!recording) return;
  try {
    const driver = raster
      ? (() => {
          const bytes = rasterBytes(raster);
          return { w: raster.width, h: raster.height, hash: fnv1a(bytes), bytes };
        })()
      : undefined;
    const key = `${kind}|${JSON.stringify(args)}|${driver?.hash ?? ''}`;
    if (calls.has(key)) return;
    calls.set(key, {
      kind,
      args,
      output: { ...output, bytes: output.bytes.slice() },
      raster: driver,
    });
  } catch (e) {
    recordErrors.push(`${kind}: ${e instanceof Error ? e.message : String(e)}`);
  }
}

/** The origin a mask is cooked against; `{0, 0}` when the caller leaves it out. */
const originOf = (p: { x: number; y: number } | undefined) => p ?? { x: 0, y: 0 };

function wrapDeps(
  deps: Pick<
    CookDeps,
    'rasterizeVector' | 'rasterizeText' | 'rasterizeVectorMask' | 'rasterizePixelMask'
  >,
): void {
  const vector = deps.rasterizeVector;
  deps.rasterizeVector = (paths, fillRule, rect, width, height, factor) => {
    const out = vector(paths, fillRule, rect, width, height, factor);
    record(
      'vector',
      { paths, fillRule, rect, width, height, factor },
      {
        type: 'rgba',
        w: width,
        h: height,
        bytes: out,
      },
    );
    return out;
  };
  const text = deps.rasterizeText;
  deps.rasterizeText = (node, geometry, rect, width, height, factor) => {
    const out = text(node, geometry, rect, width, height, factor);
    // only what the fill reads, not the content, the font or the modifiers
    const { fill, stroke, position } = node;
    record(
      'text',
      { node: { fill, stroke, position }, paths: geometry.paths, rect, width, height, factor },
      { type: 'rgba', w: width, h: height, bytes: out },
    );
    return out;
  };
  const vectorMask = deps.rasterizeVectorMask;
  deps.rasterizeVectorMask = (
    paths,
    fillRule,
    ref,
    vt,
    docSize,
    ct,
    cSize,
    width,
    height,
    factor,
    origin,
  ) => {
    const out = vectorMask(
      paths,
      fillRule,
      ref,
      vt,
      docSize,
      ct,
      cSize,
      width,
      height,
      factor,
      origin,
    );
    record(
      'vectorMask',
      {
        paths,
        fillRule,
        ref: {
          featherPx: ref.featherPx,
          expand: ref.expand,
          invert: ref.invert,
          space: ref.space,
          attachTransform: ref.attachTransform,
        },
        vectorTransform2d: vt,
        documentSize: docSize,
        consumerTransform2d: ct,
        consumerSourceSize: cSize,
        width,
        height,
        factor,
        consumerOrigin: originOf(origin),
      },
      { type: 'plane', w: width, h: height, bytes: out },
    );
    return out;
  };
  const pixelMask = deps.rasterizePixelMask;
  deps.rasterizePixelMask = (raster, ref, dt, dSize, ct, cSize, width, height, factor, origin) => {
    const out = pixelMask(raster, ref, dt, dSize, ct, cSize, width, height, factor, origin);
    record(
      'pixelMask',
      {
        ref: { channel: ref.channel, low: ref.low, high: ref.high, invert: ref.invert },
        driverTransform2d: dt,
        driverSourceSize: dSize,
        consumerTransform2d: ct,
        consumerSourceSize: cSize,
        width,
        height,
        factor,
        consumerOrigin: originOf(origin),
      },
      { type: 'plane', w: width, h: height, bytes: out },
      raster,
    );
    return out;
  };
}

// `productionFullResCookDeps` copied the function references when it was made, so it is wrapped
// as well as the live deps (the dump doesn't export, but a call it made would be missed silently).
wrapDeps(productionCookDeps);
wrapDeps(productionFullResCookDeps);

/** The calls as files: one JSON per call, its output, and each driver raster once. */
function rasterFiles(): Map<string, Uint8Array> {
  const files = new Map<string, Uint8Array>();
  const text = (v: unknown) => new TextEncoder().encode(JSON.stringify(v, null, 1));
  let n = 0;
  for (const call of calls.values()) {
    n++;
    const id = String(n).padStart(4, '0');
    files.set(`raster/${id}.out`, call.output.bytes);
    let raster: unknown = null;
    if (call.raster) {
      const file = `driver_${call.raster.hash}.rgba`;
      files.set(`raster/${file}`, call.raster.bytes);
      raster = { w: call.raster.w, h: call.raster.h, file };
    }
    files.set(
      `raster/${id}.json`,
      text({
        kind: call.kind,
        args: call.args,
        output: { type: call.output.type, w: call.output.w, h: call.output.h, file: `${id}.out` },
        raster,
      }),
    );
  }
  return files;
}

/**
 * The dump must hold a WORKING call for everything the scene made at WORKING: a recorder that
 * missed the first cook would otherwise leave a thin dump that passes. Coarse (does a call with
 * this layer's shape, or this mask's settings, exist), not a re-run of the cook.
 */
function checkCallsCovered(scene: Scene): void {
  const working = [...calls.values()].filter((c) => c.args.factor === 0.5);
  const hasShape = (
    kind: CallKind,
    paths: unknown,
    extra?: (a: Record<string, unknown>) => boolean,
  ) =>
    working.some(
      (c) =>
        c.kind === kind &&
        JSON.stringify(c.args.paths) === JSON.stringify(paths) &&
        (extra?.(c.args) ?? true),
    );
  const missing: string[] = [];
  for (const n of scene.nodes) {
    if (!n.visible || n.state === 'locked') continue;
    if (n.type === 'vector' && 'paths' in n && !hasShape('vector', n.paths)) {
      missing.push(`vector layer ${n.id}`);
    }
    if (isTextNode(n) && (n.fill || n.stroke)) {
      const at = JSON.stringify(n.position);
      const drawn = working.some(
        (c) =>
          c.kind === 'text' &&
          JSON.stringify((c.args.node as { position: unknown }).position) === at,
      );
      if (!drawn) missing.push(`text layer ${n.id}`);
    }
    for (const m of n.modifiers) {
      if (!m.enabled || !m.maskId) continue;
      const ref = scene.maskRefs?.[m.maskId];
      if (!ref) continue;
      const same = (a: Record<string, unknown>, keys: string[]) =>
        keys.every(
          (k) =>
            JSON.stringify((a.ref as Record<string, unknown>)[k]) ===
            JSON.stringify((ref as unknown as Record<string, unknown>)[k]),
        );
      const found = working.some(
        (c) =>
          c.kind === (isPixelMaskRef(ref) ? 'pixelMask' : 'vectorMask') &&
          same(
            c.args,
            isPixelMaskRef(ref)
              ? ['channel', 'low', 'high', 'invert']
              : ['featherPx', 'expand', 'invert'],
          ),
      );
      if (!found) missing.push(`the mask on ${n.id}/${m.id}`);
    }
  }
  if (recordErrors.length > 0) throw new Error(`recording failed: ${recordErrors.join('; ')}`);
  if (missing.length > 0) {
    throw new Error(`no WORKING rasteriser call was recorded for ${missing.join(', ')}`);
  }
}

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

  checkCallsCovered(scene);
  for (const [name, bytes] of rasterFiles()) files.set(name, bytes);

  return {
    files,
    meta: {
      rasterCalls: calls.size,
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
  if (!text) {
    recording = false;
    calls.clear();
    return;
  }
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
