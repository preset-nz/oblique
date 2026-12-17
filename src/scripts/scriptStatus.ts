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
  set: (status: ScriptStatus) => void;
}

export const useScriptStatusStore = create<ScriptStatusState>((set) => ({
  byLayer: {},
  set: (status) => set((s) => ({ byLayer: { ...s.byLayer, [status.layerId]: status } })),
}));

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
