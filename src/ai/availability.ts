import { aiAvailable } from '@preset.nz/app-kit/core';
import { create } from 'zustand';

/**
 * Whether the AI features exist on this machine (platform-support.md): macOS only for now. The
 * platform is an input, not a `cfg`, so everything is built everywhere and the webview simply
 * doesn't mount the AI tools and Settings sections when the host says no. Rust's menu and model
 * list took the same answer (`menu::commands`, `models::registry`); this is the webview's one
 * ask, made once at launch (`App`).
 *
 * False until the host has answered, and false if it can't: a tool that appears a moment late is
 * better than one that flashes up on a machine that can't run it.
 */
interface AiAvailabilityState {
  available: boolean;
}

export const useAiAvailabilityStore = create<AiAvailabilityState>(() => ({ available: false }));

/** Ask the host once and keep its answer. `ask` is injected for tests. */
export async function loadAiAvailability(
  ask: () => Promise<boolean> = aiAvailable,
): Promise<boolean> {
  let available = false;
  try {
    available = (await ask()) === true;
  } catch (err) {
    console.error('[ai] could not ask whether AI is available:', err);
  }
  useAiAvailabilityStore.setState({ available });
  return available;
}

/** For components: whether to mount the AI tools and Settings sections. */
export function useAiAvailable(): boolean {
  return useAiAvailabilityStore((s) => s.available);
}
