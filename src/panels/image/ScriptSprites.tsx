import { type FieldDef, type FieldRenderer, registerFieldRenderer } from '@preset.nz/facets';
import { Icons } from '@preset.nz/ux-kit';
import { open } from '@tauri-apps/plugin-dialog';
import { useState } from 'react';
import { LabelTip } from '@/components/LabelTip';
import {
  colourToHex,
  hexToColour,
  type ScriptPaletteFieldDef,
  type ScriptSpritesFieldDef,
} from '@/panels/stack/modifierScope';
import { useChangeGesture } from '@/scene/gestures';
import { useSceneStore } from '@/scene/store';
import {
  isScriptNode,
  type PaletteStop,
  type PixelNode,
  type ScriptGenerator,
} from '@/scene/types';
import { useScriptStatusStore } from '@/scripts/scriptStatus';
import {
  addStopAfter,
  gradientCss,
  spriteCandidates,
  spriteRows,
  withoutStop,
  withStop,
} from './spriteSet';

/**
 * The script panel's custom facets field kinds, drawn when the script declares them:
 * `script-sprites` (`param.sprites()`) and `script-palette` (`param.palette()`). The heading is
 * the field's label.
 */

type ScriptNode = PixelNode & { generator: ScriptGenerator };

const NO_LOG: [string, string][] = [];
const HEADING = 'text-[11px] font-semibold uppercase tracking-wider text-muted-foreground';

const BUTTON =
  'rounded border border-neutral-700 px-2 py-1 text-neutral-200 hover:bg-neutral-800 disabled:opacity-50';

/**
 * The script layer's sprite set (sketchbook story 2): Dot, Streak, Ring and Puff are fixed at 0
 * to 3, then the layer's own from 4. A sprite is another pixel layer's cooked pixels, or a
 * picture file. Rust holds the set and refuses what would loop; this sends the commands.
 */
function SpritesSection({
  label,
  description,
  node,
  locked,
  log,
}: {
  label: string;
  description?: string;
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
    <div className="flex flex-col gap-1" data-testid="script-sprites">
      <LabelTip description={description}>
        <div className={HEADING}>{label}</div>
      </LabelTip>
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
 * whole palette in one `values.set`, and one colour picker session is one undo step.
 */
function PaletteSection({
  label,
  description,
  stops,
  locked,
  write,
}: {
  label: string;
  description?: string;
  stops: PaletteStop[];
  locked: boolean;
  write: (next: PaletteStop[]) => void;
}) {
  const gesture = useChangeGesture();
  return (
    <div className="flex flex-col gap-1" data-testid="script-palette">
      <LabelTip description={description}>
        <div className={HEADING}>{label}</div>
      </LabelTip>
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
                gesture.change(() =>
                  write(withStop(stops, i, { colour: hexToColour(e.target.value, s.colour[3]) })),
                )
              }
              onBlur={gesture.end}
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

/** The sprite list of the layer the field names, with what its last run said about them. */
function SpritesField({
  label,
  description,
  layerId,
  locked,
}: {
  label: string;
  description?: string;
  layerId: string;
  locked: boolean;
}) {
  const node = useSceneStore((s) => s.scene.nodes.find((n) => n.id === layerId));
  const log = useScriptStatusStore((s) => s.byLayer[layerId]?.log ?? NO_LOG);
  if (!node || !isScriptNode(node)) return null;
  return (
    <SpritesSection label={label} description={description} node={node} locked={locked} log={log} />
  );
}

// facets calls a renderer as a function, so the hooks live in the components these return.
const SpritesRenderer: FieldRenderer<FieldDef> = ({ field, disabled, onChange }) => {
  const { id, label, description, layerId } = field as unknown as ScriptSpritesFieldDef;
  return (
    <SpritesField
      key={`${layerId}:${id}`}
      label={label}
      description={description}
      layerId={layerId}
      locked={disabled || !onChange}
    />
  );
};

const PaletteRenderer: FieldRenderer<FieldDef> = ({ field, value, disabled, onChange }) => {
  const { label, description } = field as unknown as ScriptPaletteFieldDef;
  return (
    <PaletteSection
      label={label}
      description={description}
      stops={value as PaletteStop[]}
      locked={disabled || !onChange}
      write={(next) => onChange?.(next)}
    />
  );
};

/** Registers the script panel's custom kinds. Idempotent. */
export function registerScriptFieldRenderers(): void {
  registerFieldRenderer('script-sprites', SpritesRenderer);
  registerFieldRenderer('script-palette', PaletteRenderer);
}
