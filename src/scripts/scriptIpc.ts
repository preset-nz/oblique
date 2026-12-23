import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { ScriptParamSpec } from '@/sidecar/opsCache';

/** What Rust says of a script layer: see `scriptStatus.ts`, which holds it per layer. */
export interface ScriptDescribe {
  class?: string;
  description?: string;
  /** What the file declares, in class-body order: params as the sidecar's `ParamSpec` dicts (the
   * same shape an op's are), and the controls (seed, units, ink, line width). */
  params: ScriptParamSpec[];
  imports?: string[];
}

export interface ScriptError {
  /** `script`, `timeout`, `untrusted` or `missing`: an untrusted script asks, a missing file is the path field's, the others report. */
  code?: string;
  message: string;
  file?: string | null;
  line?: number | null;
}

export interface ScriptStatus {
  layerId: string;
  describe?: ScriptDescribe;
  error?: ScriptError;
  warnings: number;
  /** `[level, text]` of the last run. */
  log: [string, string][];
  running: boolean;
}

/**
 * The script layer's Tauri IPC, all of it (sketchbook story 1): Rust's `script-status` event and
 * its three commands. Not sidecar frame IPC; the one place the script layer touches Tauri.
 */
export const listenScriptStatus = (on: (status: ScriptStatus) => void): Promise<() => void> =>
  listen<ScriptStatus>('script-status', (e) => on(e.payload));

/** What Rust holds for every script layer of the open document. */
export const scriptStatusAll = (): Promise<ScriptStatus[]> =>
  invoke<ScriptStatus[]>('script_status_all');

/** Trusts the script file a layer reads (by its content), so it runs. */
export const scriptTrust = (layerId: string): Promise<void> => invoke('script_trust', { layerId });

/** Writes the starter beside the saved document and returns its path. */
export const scriptNew = (): Promise<string> => invoke<string>('script_new');
