import { create } from 'zustand';
import { listenScriptStatus, type ScriptStatus, scriptStatusAll } from './scriptIpc';

export type { ScriptDescribe, ScriptError, ScriptStatus } from './scriptIpc';

/**
 * What Rust knows of a script layer (sketchbook story 1): the file's declarations, the last run's
 * log and warnings, and the error that blanked the layer. The webview never runs or describes a
 * script itself: Rust owns both, so the rule is in one place, and this store only holds what the
 * `script-status` event says, per layer.
 */

interface ScriptStatusState {
  byLayer: Record<string, ScriptStatus>;
  /**
   * The layers whose run has lasted longer than {@link COOKING_DELAY_MS}: what a row shows as
   * cooking. `running` in a status is true from the moment the run is sent, so a run that answers
   * quickly never reaches here and the row doesn't flicker.
   */
  cooking: Record<string, true>;
  set: (status: ScriptStatus) => void;
}

/** How long a run goes on before its row says it is cooking. */
export const COOKING_DELAY_MS = 300;

/** The run each layer is waiting on, to show as cooking if it is still going. */
const timers = new Map<string, ReturnType<typeof setTimeout>>();

export const useScriptStatusStore = create<ScriptStatusState>((set, get) => ({
  byLayer: {},
  cooking: {},
  set: (status) => {
    const id = status.layerId;
    set((s) => ({ byLayer: { ...s.byLayer, [id]: status } }));
    if (status.running) {
      // a status that comes while the run goes on (a describe) doesn't restart the wait
      if (timers.has(id) || get().cooking[id]) return;
      timers.set(
        id,
        setTimeout(() => {
          timers.delete(id);
          if (get().byLayer[id]?.running) set((s) => ({ cooking: { ...s.cooking, [id]: true } }));
        }, COOKING_DELAY_MS),
      );
      return;
    }
    const pending = timers.get(id);
    if (pending !== undefined) {
      clearTimeout(pending);
      timers.delete(id);
    }
    if (get().cooking[id]) {
      set((s) => {
        const { [id]: _done, ...rest } = s.cooking;
        return { cooking: rest };
      });
    }
  },
}));

/** Whether a script layer's row shows as cooking: its run has gone on for more than 300 ms. */
export function useScriptCooking(layerId: string): boolean {
  return useScriptStatusStore((s) => s.cooking[layerId] === true);
}

/** The first line of a failure, for a tooltip. */
export function firstLine(message: string): string {
  return message.split('\n')[0] ?? message;
}

/** Whether a script layer shows red (an error, or a script that hasn't been allowed to run), amber (warnings) or neither. */
export function badgeOf(status: ScriptStatus | undefined): 'error' | 'warning' | null {
  if (!status) return null;
  if (status.error) return 'error';
  return status.warnings > 0 ? 'warning' : null;
}

/**
 * Listens for `script-status` and asks Rust for what it already holds (a reload of the webview
 * loses the store, not Rust's). Call once, from `App`. Returns the unlisten function.
 */
export async function startScriptStatus(): Promise<() => void> {
  const unlisten = await listenScriptStatus((status) =>
    useScriptStatusStore.getState().set(status),
  );
  const held = await scriptStatusAll();
  for (const status of held) useScriptStatusStore.getState().set(status);
  return unlisten;
}
