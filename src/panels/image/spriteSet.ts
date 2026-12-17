import {
  BUILTIN_SPRITES,
  isPixelNode,
  isScriptNode,
  type PaletteStop,
  type SceneNode,
  type ScriptGenerator,
} from '@/scene/types';

/** One row of the Sprites section: its number, its name, and whether it can be changed. */
export interface SpriteRow {
  index: number;
  name: string;
  /** A built-in is fixed; an own sprite can be removed and moved. */
  builtin: boolean;
  /** Its file is gone (the run's log says so), so the row carries a missing tag. */
  missing: boolean;
  /** Its position in the layer's own sprites (builtins have none). */
  own?: number;
}

/**
 * The sprite set as the section lists it: the built-in four (0 to 3), then the layer's own from 4.
 * `warnings` is the script's log: a file that is missing leaves "sprite '<name>' is missing".
 */
export function spriteRows(
  generator: Pick<ScriptGenerator, 'sprites'>,
  log: readonly (readonly [string, string])[] = [],
): SpriteRow[] {
  const rows: SpriteRow[] = BUILTIN_SPRITES.map((name, index) => ({
    index,
    name,
    builtin: true,
    missing: false,
  }));
  generator.sprites.forEach((sp, own) => {
    rows.push({
      index: BUILTIN_SPRITES.length + own,
      name: sp.name,
      builtin: false,
      missing:
        sp.file !== undefined &&
        log.some(([l, t]) => l === 'warn' && t === `sprite '${sp.name}' is missing`),
      own,
    });
  });
  return rows;
}

/**
 * The pixel layers Add sprite > Layer… offers: not the script's own layer, not one already in the
 * set, and not one that reads the script (a sprite layer that took its look from this layer would
 * make a loop; Rust refuses it with the layers named, this just doesn't offer it).
 */
export function spriteCandidates(nodes: readonly SceneNode[], script: SceneNode): SceneNode[] {
  if (!isScriptNode(script)) return [];
  const have = new Set(script.generator.sprites.flatMap((s) => (s.layer ? [s.layer] : [])));
  const readsScript = (n: SceneNode, seen = new Set<string>()): boolean => {
    if (seen.has(n.id)) return false;
    seen.add(n.id);
    for (const m of n.modifiers ?? []) {
      const ids = [m.driver?.nodeId, ...(m.maskId ? [m.maskId] : [])];
      for (const id of ids) {
        if (!id) continue;
        if (id === script.id) return true;
        const next = nodes.find((x) => x.id === id);
        if (next && readsScript(next, seen)) return true;
      }
    }
    if (isScriptNode(n)) {
      for (const s of n.generator.sprites) {
        if (!s.layer) continue;
        if (s.layer === script.id) return true;
        const next = nodes.find((x) => x.id === s.layer);
        if (next && readsScript(next, seen)) return true;
      }
    }
    return false;
  };
  return nodes.filter(
    (n) => isPixelNode(n) && n.id !== script.id && !have.has(n.id) && !readsScript(n),
  );
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

/** The palette with stop `i` changed. Positions are kept 0 to 1 and the list stays in order. */
export function withStop(
  stops: PaletteStop[],
  i: number,
  change: Partial<PaletteStop>,
): PaletteStop[] {
  const next = stops.map((s, j) => (j === i ? { ...s, ...change } : s));
  if (change.at !== undefined) next[i] = { ...next[i], at: clamp01(change.at) };
  return [...next].sort((a, b) => a.at - b.at);
}

/** A new stop midway between stop `i` and the next, in the colour the gradient has there. */
export function addStopAfter(stops: PaletteStop[], i: number): PaletteStop[] {
  const a = stops[Math.min(i, stops.length - 1)];
  const b = stops[Math.min(i + 1, stops.length - 1)];
  const mid: PaletteStop = {
    at: (a.at + b.at) / 2,
    colour: [0, 1, 2]
      .map((k) => (a.colour[k] + b.colour[k]) / 2)
      .concat(1) as PaletteStop['colour'],
  };
  const next = [...stops];
  next.splice(i + 1, 0, mid);
  return next;
}

/** The palette without stop `i`; two stops is the least a gradient has. */
export function withoutStop(stops: PaletteStop[], i: number): PaletteStop[] {
  return stops.length <= 2 ? stops : stops.filter((_, j) => j !== i);
}

/** The gradient bar's CSS: the stops in order, as they will colour a point's value. */
export function gradientCss(stops: PaletteStop[]): string {
  const part = (v: number) => Math.round(clamp01(v) * 255);
  const list = stops
    .map(
      (s) =>
        `rgb(${part(s.colour[0])} ${part(s.colour[1])} ${part(s.colour[2])}) ${Math.round(s.at * 100)}%`,
    )
    .join(', ');
  return `linear-gradient(to right, ${list})`;
}
