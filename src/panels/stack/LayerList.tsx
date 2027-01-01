import { Icons, notify, Tooltip, TooltipContent, TooltipTrigger } from '@preset.nz/ux-kit';
import { useEffect, useRef } from 'react';
import { cookLayerFull } from '@/app/cookFeed';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Slider } from '@/components/ui/slider';
import { missingFontTooltip, useMissingFont } from '@/fonts/missingFonts';
import * as cache from '@/scene/cache';
import { useCacheVersionStore } from '@/scene/cache';
import { deleteNode } from '@/scene/deleteNode';
import { usePointerGesture } from '@/scene/gestures';
import type { PickHow } from '@/scene/selection';
import { useSceneStore } from '@/scene/store';
import type { BlendMode, SceneNode, TextNode } from '@/scene/types';
import { isScriptNode, isTextNode, isVectorNode } from '@/scene/types';
import { badgeOf, firstLine, useScriptCooking, useScriptStatusStore } from '@/scripts/scriptStatus';
import { layerDrop, layerNodes } from './dragReorder';
import { padlockAriaLabel, padlockClickIgnored, padlockVisualState } from './lockUi';
import { useNodeRename } from './nodeRename';
import { type SpanRole, spanRoles } from './spanRoles';
import { useDragReorder } from './useDragReorder';

/**
 * Minimal layer list (03-compositor "Minimal layer list in the Stack tab").
 * One row per `scene.nodes` entry except the saved selections (selections-panel.md), rendered
 * in array order — index 0 is the TOP of the stack (compositor's bottom-up walk paints array-end-first;
 * see composite.ts), so the list reads Photoshop-style top-to-bottom.
 *
 * Reorder/visibility/opacity/blend all go through `setNodeProp`/`reorderNode`
 * — compositing-only mutations, no dirty flag, no recook (dirty rule 4).
 * Reordering is a drag on the row's grip (`useDragReorder`, drag-reorder.md);
 * the keyboard path is the Layer menu (`src/app/menu.ts`).
 * Modifier editing stays in the debug StackPanel until Epic 04.
 */

const THUMB_SIZE = 40;

const BLEND_MODES: BlendMode[] = [
  'normal',
  'multiply',
  'screen',
  'overlay',
  'darken',
  'lighten',
  'difference',
];

/**
 * Contain-fit rectangle for drawing a `srcW x srcH` bitmap into a
 * `box x box` square, centred. Pure — no canvas/DOM dependency, so it's
 * unit-testable under this repo's jsdom-less vitest setup.
 */
export function fitContain(
  srcW: number,
  srcH: number,
  box: number,
): { x: number; y: number; w: number; h: number } {
  if (srcW <= 0 || srcH <= 0 || box <= 0) return { x: 0, y: 0, w: 0, h: 0 };
  const scale = Math.min(box / srcW, box / srcH);
  const w = srcW * scale;
  const h = srcH * scale;
  return { x: (box - w) / 2, y: (box - h) / 2, w, h };
}

/**
 * Target index for an up/down reorder nudge, or `null` if the row is
 * already at that edge (button should be disabled). Pure. No longer used by
 * the layer rows (drag-reorder.md replaced their arrows with a grip), but
 * `VectorsPanel`'s path list still nudges with it.
 */
export function nudgeIndex(
  currentIndex: number,
  direction: 'up' | 'down',
  length: number,
): number | null {
  const target = direction === 'up' ? currentIndex - 1 : currentIndex + 1;
  if (target < 0 || target >= length) return null;
  return target;
}

function Thumbnail({ node }: { node: SceneNode }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const cacheVersion = useCacheVersionStore((s) => s.cacheVersion);

  // cacheVersion is a redraw trigger only (cache.getThumb reads the module-scope
  // cache map, not React state) — it must stay in the deps array.
  // biome-ignore lint/correctness/useExhaustiveDependencies: trigger-only dep, not read in the body
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    ctx.clearRect(0, 0, THUMB_SIZE, THUMB_SIZE);
    const bitmap = cache.getThumb(node.id);
    if (!bitmap) return;
    const { x, y, w, h } = fitContain(bitmap.width, bitmap.height, THUMB_SIZE);
    ctx.drawImage(bitmap, x, y, w, h);
  }, [node.id, cacheVersion]);

  return (
    <canvas
      ref={canvasRef}
      width={THUMB_SIZE}
      height={THUMB_SIZE}
      className="rounded bg-neutral-800 shrink-0"
    />
  );
}

/** Amber badge on a text row whose font isn't installed (missing-fonts.md); mirrors the pixel source-missing treatment. */
function FontMissingBadge({ node }: { node: TextNode }) {
  const missing = useMissingFont(node.font);
  if (!missing) return null;
  const hint = missingFontTooltip(node.font, missing.substitute);
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Icons.WarningIcon
            size={14}
            className="shrink-0 text-amber-400"
            role="img"
            aria-label={hint}
          />
        }
      />
      <TooltipContent>{hint}</TooltipContent>
    </Tooltip>
  );
}

/**
 * On a script row: red for an error or a script that hasn't been allowed to run, amber for
 * warnings (sketchbook story 1). The tooltip is the first line of the message.
 */
function ScriptBadge({ layerId }: { layerId: string }) {
  const status = useScriptStatusStore((s) => s.byLayer[layerId]);
  const cooking = useScriptCooking(layerId);
  const kind = badgeOf(status);
  const spinner = cooking && (
    <Tooltip>
      <TooltipTrigger
        render={
          <Icons.SpinnerIcon
            size={14}
            className="shrink-0 animate-spin text-neutral-400"
            role="img"
            aria-label="Running the script"
          />
        }
      />
      <TooltipContent>Running the script…</TooltipContent>
    </Tooltip>
  );
  if (!kind || !status) return spinner || null;
  const hint = status.error
    ? firstLine(status.error.message)
    : `${status.warnings} ${status.warnings === 1 ? 'warning' : 'warnings'} from the last run`;
  return (
    <>
      {spinner}
      <Tooltip>
        <TooltipTrigger
          render={
            <Icons.WarningIcon
              size={14}
              className={`shrink-0 ${kind === 'error' ? 'text-red-400' : 'text-amber-400'}`}
              role="img"
              aria-label={hint}
            />
          }
        />
        <TooltipContent>{hint}</TooltipContent>
      </Tooltip>
    </>
  );
}

// Mask-span members (layer-list-span-indent.md): indented one level with a muted
// left rail. The rail extends up across the list's gap-1 so consecutive members
// (and the mask row above) read as one connected guide. Padding only, no nesting.
const MEMBER_ROW_CLASS =
  'relative ml-3 rounded-l-none before:absolute before:-top-1 before:bottom-0 before:left-0 before:w-px before:bg-neutral-700';

function LayerRow({
  node,
  index,
  selected,
  spanRole,
  dragging,
  gripProps,
  onPick,
}: {
  node: SceneNode;
  index: number;
  selected: boolean;
  spanRole: SpanRole;
  /** This row is the one being dragged — dimmed in place; the list doesn't reflow until the drop. */
  dragging: boolean;
  gripProps: ReturnType<typeof useDragReorder>['gripProps'];
  onPick: (how: PickHow) => void;
}) {
  const setNodeProp = useSceneStore((s) => s.setNodeProp);
  const lockNode = useSceneStore((s) => s.lockNode);
  const unlockNode = useSceneStore((s) => s.unlockNode);
  const bakingNodeIds = useSceneStore((s) => s.bakingNodeIds);
  const beginOpacityGesture = usePointerGesture();

  // Inline rename (rename-nodes.md), shared with the Selections tab (nodeRename.tsx).
  const rename = useNodeRename(node);

  const padlockState = padlockVisualState(node, node.id, bakingNodeIds);

  // Ctrl stands for Cmd on Windows; on a Mac Ctrl-click opens a menu and is never a click.
  const pickBy = (e: { metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }) =>
    onPick(e.metaKey || e.ctrlKey ? 'toggle' : e.shiftKey ? 'run' : 'one');

  function togglePadlock() {
    if (padlockClickIgnored(node.id, bakingNodeIds)) return; // in-flight bake — ignore further clicks
    if (padlockState === 'locked') {
      unlockNode(node.id);
      return;
    }
    lockNode(node.id, cookLayerFull).catch((err) => {
      // Same posture as export's own cook-failure surface (project/export.ts).
      notify({
        message: 'Lock failed',
        kind: 'error',
        description: err instanceof Error ? err.message : String(err),
      });
    });
  }

  // Shared between the select-button and the rename-input variants of the row
  // lead, so entering edit mode doesn't make the thumbnail flicker out.
  const rowLead = (
    <>
      <Thumbnail node={node} />
      {/* Mask-span affordance (mask-span-scoping.md): a mask-output node
          clips everything below it since the previous mask node — this
          icon is the only thing that makes that span structure readable
          in the list. */}
      {node.output === 'mask' && (
        <Tooltip>
          <TooltipTrigger
            render={
              <Icons.MaskHappyIcon
                size={14}
                className="shrink-0 text-amber-400"
                aria-label="Mask node"
              />
            }
          />
          <TooltipContent>Mask — clips the span below it</TooltipContent>
        </Tooltip>
      )}
      {isTextNode(node) && <FontMissingBadge node={node} />}
      {isScriptNode(node) && <ScriptBadge layerId={node.id} />}
    </>
  );

  return (
    // The whole row selects (dogfood 2026-07-05: the label-only target kept
    // getting missed) — every inner control already stopPropagation()s its
    // own clicks. Keyboard access stays on the label <button> below, so the
    // div-level onClick is a pointer-only convenience, not the a11y path.
    // biome-ignore lint/a11y/useKeyWithClickEvents: keyboard path is the inner button
    // biome-ignore lint/a11y/noStaticElementInteractions: same — pointer-only convenience
    <div
      onClick={(e) => {
        // Base UI popups portal out of the DOM but not out of the React tree, so a
        // click on a Select item or Popover content bubbles here; only clicks that
        // land inside the row select it.
        if (!e.currentTarget.contains(e.target as Node)) return;
        pickBy(e);
      }}
      // Shift-click picks a run of rows, not the text between them.
      onMouseDown={(e) => {
        if (e.shiftKey && !rename.editing) e.preventDefault();
      }}
      data-reorder-index={index}
      className={`flex cursor-pointer items-center gap-2 rounded p-1 ${selected ? 'bg-neutral-800' : ''} ${spanRole === 'member' ? MEMBER_ROW_CLASS : ''} ${dragging ? 'opacity-40' : ''}`}
    >
      {/* Drag grip (drag-reorder.md): the only drag origin, so row clicks and
          the controls inside the row behave as before. Live on locked nodes —
          layer order is compositing-only. */}
      <Tooltip>
        <TooltipTrigger
          render={
            <button
              type="button"
              aria-label="Drag to reorder layer"
              className="shrink-0 cursor-grab touch-none text-neutral-500 hover:text-neutral-300 active:cursor-grabbing"
              {...gripProps(index)}
            />
          }
        >
          <Icons.DotsSixVerticalIcon size={14} />
        </TooltipTrigger>
        <TooltipContent>Drag to reorder</TooltipContent>
      </Tooltip>
      {rename.editing ? (
        <div className="flex flex-1 items-center gap-2 min-w-0">
          {rowLead}
          {rename.input}
        </div>
      ) : (
        <button
          type="button"
          // Stops here, or the row would pick a second time and undo a Cmd-click.
          onClick={(e) => {
            e.stopPropagation();
            pickBy(e);
          }}
          // Double-click is the discoverable rename gesture, F2 the keyboard
          // one (rename-nodes.md). Both live on the button rather than the
          // label <span> — a static element with a handler trips
          // a11y/noStaticElementInteractions, and the wider target matches the
          // whole-row-selects call from the 2026-07-05 dogfood.
          onDoubleClick={(e) => {
            e.stopPropagation();
            rename.start();
          }}
          onKeyDown={(e) => {
            if (e.key === 'F2') {
              e.preventDefault();
              rename.start();
            }
          }}
          className="flex flex-1 items-center gap-2 text-left min-w-0"
        >
          {rowLead}
          <span className="min-w-0 truncate flex-1 text-xs" title={node.label}>
            {node.label}
          </span>
        </button>
      )}
      <div className="flex flex-1 flex-col gap-1 min-w-0">
        <div className="flex items-center gap-2">
          {(isVectorNode(node) || isTextNode(node)) && (
            <Tooltip>
              <TooltipTrigger
                render={
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      setNodeProp(node.id, {
                        output: node.output === 'mask' ? 'image' : 'mask',
                      });
                    }}
                    aria-label={node.output === 'mask' ? 'Use as image' : 'Use as mask'}
                    className={node.output === 'mask' ? 'text-amber-400' : 'text-neutral-500'}
                  />
                }
              >
                <Icons.MaskHappyIcon size={14} />
              </TooltipTrigger>
              <TooltipContent>
                {node.output === 'mask' ? 'Use as image' : 'Use as mask'}
              </TooltipContent>
            </Tooltip>
          )}
          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    setNodeProp(node.id, { visible: !node.visible });
                  }}
                  aria-label={node.visible ? 'Hide layer' : 'Show layer'}
                />
              }
            >
              {node.visible ? <Icons.EyeIcon size={14} /> : <Icons.EyeSlashIcon size={14} />}
            </TooltipTrigger>
            <TooltipContent>{node.visible ? 'Hide layer' : 'Show layer'}</TooltipContent>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  disabled={padlockState === 'baking'}
                  onClick={(e) => {
                    e.stopPropagation();
                    togglePadlock();
                  }}
                  aria-label={padlockAriaLabel(padlockState)}
                  className={padlockState === 'locked' ? 'text-amber-400' : 'text-neutral-500'}
                />
              }
            >
              {padlockState === 'baking' ? (
                <Icons.SpinnerIcon size={14} className="animate-spin" />
              ) : padlockState === 'locked' ? (
                <Icons.LockIcon size={14} />
              ) : (
                <Icons.LockOpenIcon size={14} />
              )}
            </TooltipTrigger>
            <TooltipContent>
              {padlockState === 'baking'
                ? 'Baking full quality…'
                : padlockState === 'locked'
                  ? 'Unlock layer'
                  : 'Lock layer — bakes full quality and freezes edits'}
            </TooltipContent>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  aria-label="Delete layer"
                  className="ml-auto text-neutral-500 hover:text-red-400"
                  onClick={(e) => {
                    e.stopPropagation();
                    deleteNode(node.id);
                  }}
                />
              }
            >
              <Icons.TrashIcon size={14} />
            </TooltipTrigger>
            <TooltipContent>Delete layer</TooltipContent>
          </Tooltip>
        </div>
        <Slider
          value={[Math.round(node.opacity * 100)]}
          min={0}
          max={100}
          step={1}
          onValueChange={(value) =>
            setNodeProp(node.id, { opacity: (typeof value === 'number' ? value : value[0]) / 100 })
          }
          // Undo/history transaction boundary (Epic 13): onValueChange fires continuously while
          // dragged, so one drag is one step. It ends on the window's pointerup or pointercancel,
          // not on Base UI's onValueCommitted: that fires only when a press changed the value,
          // and only for a primary press on the control, so a press on the thumb that moves
          // nothing would never end the step.
          onPointerDown={(e) => {
            if (e.button === 0) beginOpacityGesture();
          }}
          onClick={(e) => e.stopPropagation()}
        />
        {/* Dropdown, not a ToggleGroup: seven inline toggles made rows wider
            than the panel and forced horizontal scroll (dogfood 2026-07-04). */}
        <Select
          value={node.blendMode}
          onValueChange={(value) => {
            if (value) setNodeProp(node.id, { blendMode: value as BlendMode });
          }}
        >
          <SelectTrigger
            size="sm"
            className="h-6 w-fit text-xs"
            onClick={(e) => e.stopPropagation()}
            aria-label="Blend mode"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {BLEND_MODES.map((mode) => (
              <SelectItem key={mode} value={mode} className="text-xs">
                {mode}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
    </div>
  );
}

export function LayerList({
  selectedNodeId,
  alsoPickedIds,
  onPickNode,
}: {
  selectedNodeId: string | null;
  /** Layers picked beside the selected one: highlighted like it. */
  alsoPickedIds: readonly string[];
  onPickNode: (id: string, how: PickHow, rows: readonly string[]) => void;
}) {
  const nodes = useSceneStore((s) => s.scene.nodes);
  const reorderNode = useSceneStore((s) => s.reorderNode);
  const containerRef = useRef<HTMLDivElement>(null);
  const { draggingIndex, indicatorTop, gripProps } = useDragReorder({
    containerRef,
    // The rows are the layers only (saved selections have their own tab), so a row's display
    // index is not its index in `scene.nodes`: `layerDrop` converts both ends.
    onCommit: (from, to) => {
      const drop = layerDrop(nodes, from, to);
      if (drop) reorderNode(drop.id, drop.toIndex);
    },
  });

  const layers = layerNodes(nodes);
  if (layers.length === 0) return null;
  // Span roles are worked out over the whole stack and read by REAL index.
  const roles = spanRoles(nodes);

  return (
    // data-layer-list: Viewport's Enter-to-edit-text shortcut recognises focus
    // here (text-tool-and-inspector.md) without importing across panels/canvas.
    <div ref={containerRef} className="relative flex flex-col gap-1" data-layer-list="">
      {layers.map((node, index) => (
        <LayerRow
          key={node.id}
          node={node}
          index={index}
          selected={node.id === selectedNodeId || alsoPickedIds.includes(node.id)}
          spanRole={roles[nodes.indexOf(node)] ?? 'none'}
          dragging={draggingIndex === index}
          gripProps={gripProps}
          onPick={(how) =>
            onPickNode(
              node.id,
              how,
              layers.map((n) => n.id),
            )
          }
        />
      ))}
      {indicatorTop !== null && (
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 h-0.5 -translate-y-1/2 rounded bg-sky-500"
          style={{ top: indicatorTop }}
        />
      )}
    </div>
  );
}
