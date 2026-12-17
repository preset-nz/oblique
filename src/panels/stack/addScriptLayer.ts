import { notify } from '@preset.nz/ux-kit';
import { open } from '@tauri-apps/plugin-dialog';
import { useSelectionStore } from '@/scene/selection';
import { useSceneStore } from '@/scene/store';
import { scriptNew } from '@/scripts/scriptIpc';

/** The file's name without its folder or extension, for the layer's label ("sketch"). */
function labelOf(file: string): string {
  const name = file.slice(file.lastIndexOf('/') + 1);
  return name.replace(/\.py$/i, '') || 'Script';
}

/**
 * Adds a script layer on top of the stack reading `file`, selected: one store action, so one
 * command and one undo step (sketchbook story 1). Returns the new layer's id.
 */
export function addScriptLayer(file: string): string {
  const id = useSceneStore.getState().addScriptLayer(file, labelOf(file));
  useSelectionStore.getState().selectNode(id);
  return id;
}

/**
 * Layer > Add > Script: Rust writes the starter beside the saved document (`scripts/sketch.py`,
 * `sketch-2.py` and on if taken) and trusts it, and the layer reads it. A refusal (an unsaved
 * document) is a passing message.
 */
export async function addStarterScriptLayer(): Promise<string | null> {
  try {
    const file = await scriptNew();
    return addScriptLayer(file);
  } catch (e) {
    notify({ message: String(e), kind: 'error' });
    return null;
  }
}

/** Layer > Add > Script from File…: a `.py` picked from disk, referenced as picked (an absolute path, as Replace Image does). */
export async function addScriptLayerFromFile(): Promise<string | null> {
  const picked = await open({ filters: [{ name: 'Python script', extensions: ['py'] }] });
  if (!picked) return null;
  return addScriptLayer(Array.isArray(picked) ? picked[0] : picked);
}
