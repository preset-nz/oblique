import { invoke } from '@tauri-apps/api/core';
import { tryDecodeFrame } from '@/sidecar/frame';

/**
 * The only file that `invoke`s `exr_split` (a sanctioned `invoke` caller; see the depcruise
 * rule). Not sidecar frame IPC, though the answer shares the frame format
 * (`src-tauri/src/exr_import.rs`).
 */

/** What one PNG of an imported EXR holds. */
export type ExrPlane = 'picture' | 'mask' | 'depth';

export interface SplitExr {
  width: number;
  height: number;
  /** In the order picture, mask, depth; only those the file has, and at least one. */
  planes: Array<{ plane: ExrPlane; png: Uint8Array }>;
}

/** Rejects with the words of the failure: unreadable, damaged, or nothing to import. */
export async function splitExr(path: string): Promise<SplitExr> {
  let reply: unknown;
  try {
    reply = await invoke('exr_split', { path });
  } catch (err) {
    throw new Error(err instanceof Error ? err.message : String(err));
  }
  return splitExrFrom(new Uint8Array(reply as ArrayBuffer));
}

/** The answer of `exr_split`, taken apart. */
export function splitExrFrom(bytes: Uint8Array): SplitExr {
  const frame = tryDecodeFrame(bytes)?.frame;
  if (!frame) throw new Error('the EXR came back cut short');
  const { width, height, planes } = frame.header as {
    width: number;
    height: number;
    planes: Array<{ plane: ExrPlane; bytes: number }>;
  };
  let at = 0;
  return {
    width,
    height,
    planes: planes.map(({ plane, bytes: length }) => {
      // a copy each: a view would keep the whole answer alive while one PNG is held
      const png = frame.payload.slice(at, at + length);
      at += length;
      return { plane, png };
    }),
  };
}
