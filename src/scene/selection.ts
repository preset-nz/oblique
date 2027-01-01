import { create } from 'zustand';

/**
 * Discriminated-union selection store, M&T/Strata shape (port the shape,
 * not the code — see design/property-editors.md's "Lift selection / layout
 * stores" note). Clicking a layer row in the Layers panel (Epic 03) selects
 * the node; the Stack tab reads this to know which node's modifier stack to
 * render.
 */
export type Selection = { kind: 'none' } | { kind: 'node'; nodeId: string };

/** A click in the layer list: plain, Cmd-click or Shift-click. */
export type PickHow = 'one' | 'toggle' | 'run';

/**
 * `selection` is the single pick: what Properties, the transform box and the layer commands act
 * on. `also` is the layers picked beside it (layer-groups.md, slice 1), which a move takes along.
 * It is only non-empty while the single pick is a layer, and it is never saved.
 */
interface SelectionStore {
  selection: Selection;
  also: readonly string[];
  /** Picks this one alone. */
  selectNode: (nodeId: string) => void;
  /**
   * A click on a row of the layer list; `rows` is the ids of the rows it shows, top first.
   * `toggle` adds or removes one layer. `run` picks the rows from the single pick to this one.
   */
  pick: (nodeId: string, how: PickHow, rows: readonly string[]) => void;
  /**
   * Drops picked layers that are gone. `rows` is the ids of the layers there are, top first. If
   * the single pick went and others are left, the topmost of them takes its place.
   */
  prune: (rows: readonly string[]) => void;
  clear: () => void;
}

const NONE: Selection = { kind: 'none' };
const only = (nodeId: string) => ({ selection: { kind: 'node' as const, nodeId }, also: [] });

/** The first of the rows that `also` holds becomes the single pick; with none left, nothing is picked. */
function promote(rows: readonly string[], also: readonly string[]) {
  const [next, ...rest] = rows.filter((id) => also.includes(id));
  return next ? { ...only(next), also: rest } : { selection: NONE, also: [] };
}

/** Every picked layer, the single pick first. */
export function pickedIds(selection: Selection, also: readonly string[]): string[] {
  return selection.kind === 'node' ? [selection.nodeId, ...also] : [];
}

export const useSelectionStore = create<SelectionStore>((set) => ({
  selection: NONE,
  also: [],
  selectNode: (nodeId) => set(only(nodeId)),
  pick: (nodeId, how, rows) =>
    set((s) => {
      const single = s.selection.kind === 'node' ? s.selection.nodeId : null;
      // Nothing to add to: no pick, or one the list doesn't show (a saved selection).
      if (how === 'one' || single === null || !rows.includes(single)) return only(nodeId);
      if (how === 'run') {
        const ends = [rows.indexOf(single), rows.indexOf(nodeId)].sort((a, b) => a - b);
        return { also: rows.slice(ends[0], ends[1] + 1).filter((id) => id !== single) };
      }
      if (nodeId === single) return promote(rows, s.also);
      return {
        also: s.also.includes(nodeId) ? s.also.filter((id) => id !== nodeId) : [...s.also, nodeId],
      };
    }),
  prune: (rows) =>
    set((s) => {
      if (s.also.length === 0 || s.selection.kind !== 'node') return s;
      if (!rows.includes(s.selection.nodeId)) return promote(rows, s.also);
      const left = s.also.filter((id) => rows.includes(id));
      return left.length === s.also.length ? s : { also: left };
    }),
  clear: () => set({ selection: NONE, also: [] }),
}));
