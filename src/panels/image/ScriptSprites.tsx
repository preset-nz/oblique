import { Icons } from '@preset.nz/ux-kit';
import { open } from '@tauri-apps/plugin-dialog';
import { useState } from 'react';
import { colourToHex, hexToColour } from '@/panels/stack/modifierScope';
import { useSceneStore } from '@/scene/store';
import type { PixelNode, ScriptGenerator } from '@/scene/types';
import {
  addStopAfter,
  gradientCss,
  spriteCandidates,
  spriteRows,
  withoutStop,
  withStop,
} from './spriteSet';

type ScriptNode = PixelNode & { generator: ScriptGenerator };

const BUTTON =
  'rounded border border-neutral-700 px-2 py-1 text-neutral-200 hover:bg-neutral-800 disabled:opacity-50';

/**
 * The script layer's sprite set (sketchbook story 2): Dot, Streak, Ring and Puff are fixed at 0
 * to 3, then the layer's own from 4. A sprite is another pixel layer's cooked pixels, or a
 * picture file. Rust holds the set and refuses what would loop; this sends the commands.
 */
export function SpritesSection({
  node,
  locked,
  log,
}: {
  node: ScriptNode;
  locked: boolean;
  log: readonly (readonly [string, string])[];
}) {
  const nodes = useSceneStore((s) => s.scene.nodes);
  const [adding, setAdding] = useState(false);
  const rows = spriteRows(node.generator, log);
  const candidates = spriteCandidates(nodes, node);
  const own = node.generator.sprites.length;
  const act = useSceneStore.getState;

  async function addFile() {
    const picked = await open({
      filters: [{ name: 'Image', extensions: ['png', 'jpg', 'jpeg', 'webp', 'tif', 'tiff'] }],
    });
    if (!picked) return;
    act().addScriptSprite(node.id, { file: Array.isArray(picked) ? picked[0] : picked });
    setAdding(false);
  }

  return (
    <div className="flex flex-col gap-1 px-3" data-testid="script-sprites">
      <div className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">
        Sprites
      </div>
      <ul className="flex flex-col gap-0.5">
        {rows.map((r) => (
          <li key={r.index} className="flex items-center gap-2" data-sprite-index={r.index}>
            <span className="w-4 text-right tabular-nums text-neutral-500">{r.index}</span>
            <span
              className={r.builtin ? 'flex-1 text-neutral-400' : 'flex-1 truncate text-neutral-200'}
            >
              {r.name}
            </span>
            {r.missing && <span className="text-amber-400">Missing</span>}
            {!r.builtin && r.own !== undefined && (
              <span className="flex gap-0.5">
                <button
                  type="button"
                  aria-label={`Move ${r.name} up`}
                  disabled={locked || r.own === 0}
                  onClick={() =>
                    act().moveScriptSprite(node.id, r.own as number, (r.own as number) - 1)
                  }
                  className="rounded px-1 text-neutral-400 hover:text-neutral-100 disabled:opacity-30"
                >
                  <Icons.CaretUpIcon size={12} />
                </button>
                <button
                  type="button"
                  aria-label={`Move ${r.name} down`}
                  disabled={locked || r.own === own - 1}
                  onClick={() =>
                    act().moveScriptSprite(node.id, r.own as number, (r.own as number) + 1)
                  }
                  className="rounded px-1 text-neutral-400 hover:text-neutral-100 disabled:opacity-30"
                >
                  <Icons.CaretDownIcon size={12} />
                </button>
                <button
                  type="button"
                  aria-label={`Remove ${r.name}`}
                  disabled={locked}
                  onClick={() => act().removeScriptSprite(node.id, r.own as number)}
                  className="rounded px-1 text-neutral-400 hover:text-neutral-100 disabled:opacity-30"
                >
                  <Icons.XIcon size={12} />
                </button>
              </span>
            )}
          </li>
        ))}
      </ul>
      {adding ? (
        <div className="flex flex-col gap-1">
          <select
            aria-label="Layer to add as a sprite"
            className="rounded border border-neutral-700 bg-neutral-900 px-2 py-1 text-neutral-200"
            value=""
            onChange={(e) => {
              if (!e.target.value) return;
              act().addScriptSprite(node.id, { layer: e.target.value });
              setAdding(false);
            }}
          >
            <option value="">Layer…</option>
            {candidates.map((n) => (
              <option key={n.id} value={n.id}>
                {n.label}
              </option>
            ))}
          </select>
          <div className="flex gap-2">
            <button type="button" className={BUTTON} onClick={() => void addFile()}>
              File…
            </button>
            <button type="button" className={BUTTON} onClick={() => setAdding(false)}>
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <div>
          <button
            type="button"
            disabled={locked}
            className={BUTTON}
            onClick={() => setAdding(true)}
          >
            Add sprite
          </button>
        </div>
      )}
    </div>
  );
}

/**
 * The script layer's palette (sketchbook story 2): a gradient bar, and a colour and position per
 * stop. A point's `value` is read through it when the point has no colour. Every edit writes the
 * whole palette in one `values.set`, so a drag is one undo step.
 */
export function PaletteSection({ node, locked }: { node: ScriptNode; locked: boolean }) {
  const stops = node.generator.palette;
  const write = (next: typeof stops) =>
    useSceneStore.getState().setScriptValue(node.id, 'palette', next);
  return (
    <div className="flex flex-col gap-1 px-3" data-testid="script-palette">
      <div className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">
        Palette
      </div>
      <div
        className="h-3 rounded border border-neutral-700"
        style={{ background: gradientCss(stops) }}
      />
      <ul className="flex flex-col gap-1">
        {stops.map((s, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: stops have no identity; they are a position-ordered list
          <li key={i} className="flex items-center gap-2">
            <input
              type="color"
              aria-label={`Stop ${i + 1} colour`}
              disabled={locked}
              value={colourToHex(s.colour)}
              onChange={(e) =>
                write(withStop(stops, i, { colour: hexToColour(e.target.value, s.colour[3]) }))
              }
              className="h-6 w-8 rounded border border-neutral-700 bg-transparent"
            />
            <input
              type="number"
              aria-label={`Stop ${i + 1} position`}
              disabled={locked}
              min={0}
              max={1}
              step={0.05}
              value={Number(s.at.toFixed(3))}
              onChange={(e) => {
                const at = Number(e.target.value);
                if (Number.isFinite(at)) write(withStop(stops, i, { at }));
              }}
              className="w-16 rounded border border-neutral-700 bg-neutral-900 px-1 py-0.5 text-neutral-200"
            />
            <span className="flex-1" />
            <button
              type="button"
              aria-label={`Add a stop after stop ${i + 1}`}
              disabled={locked}
              onClick={() => write(addStopAfter(stops, i))}
              className="rounded px-1 text-neutral-400 hover:text-neutral-100 disabled:opacity-30"
            >
              <Icons.PlusIcon size={12} />
            </button>
            <button
              type="button"
              aria-label={`Remove stop ${i + 1}`}
              disabled={locked || stops.length <= 2}
              onClick={() => write(withoutStop(stops, i))}
              className="rounded px-1 text-neutral-400 hover:text-neutral-100 disabled:opacity-30"
            >
              <Icons.XIcon size={12} />
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
