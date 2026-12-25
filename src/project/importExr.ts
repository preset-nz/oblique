import { mkdir, writeFile } from '@tauri-apps/plugin-fs';
import { besideDir, besideRelativePath, pendingPathFor } from '@/project/besideFiles';
import { type ExrPlane, type SplitExr, splitExr } from '@/project/exrIpc';
import { setPending } from '@/project/pendingFiles';
import { useProjectMetaStore } from '@/project/projectMeta';
import { filenameOf } from '@/project/resolvePath';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import { beginTransaction, endTransaction } from '@/scene/transaction';

/**
 * An EXR with named channels (guidance design/image-channels.md) comes in as up to three pixel
 * layers: the picture, then its mask and depth, hidden, for a modifier to use. Without a picture
 * the mask, or else the depth, is the visible one. Rust writes the PNGs; here they are put beside
 * the project (held until the first Save) and the layers added as one undo step.
 */

export interface ExrDeps {
  split: (path: string) => Promise<SplitExr>;
  projectPath: () => string | null;
  mkdir: (path: string, options?: { recursive?: boolean }) => Promise<void>;
  writeFile: (path: string, bytes: Uint8Array) => Promise<void>;
  keepPending: (path: string, bytes: Uint8Array) => void;
  newId: () => string;
}

export const tauriExrDeps: ExrDeps = {
  split: splitExr,
  projectPath: () => useProjectMetaStore.getState().path,
  mkdir: (path, options) => mkdir(path, options),
  writeFile: (path, bytes) => writeFile(path, bytes),
  keepPending: setPending,
  newId: () => crypto.randomUUID(),
};

type Decode = (bytes: Uint8Array) => Promise<{ width: number; height: number } & sources.Closable>;

/** The id of the visible layer. Throws, with nothing added to the scene, if anything fails. */
export async function importExr(path: string, deps: ExrDeps, decode: Decode): Promise<string> {
  const filename = filenameOf(path);
  const split = await deps.split(path);

  // Everything that can fail happens before the first layer is added.
  const projectPath = deps.projectPath();
  const layers = [];
  for (const [i, { plane, png }] of split.planes.entries()) {
    const bitmap = await decode(png);
    layers.push({
      bitmap,
      sourcePath: await keep(plane, png, projectPath, deps),
      label: plane === 'picture' ? filename : `${filename} ${plane}`,
      visible: i === 0,
    });
  }
  const [visible, ...hidden] = layers;
  if (!visible) throw new Error('the file has no picture, mask or depth to show');

  beginTransaction('Import Image');
  try {
    const { scene, addPixelNode, setDocumentSize } = useSceneStore.getState();
    // the same rule as a PNG: only a truly empty document takes the file's size
    if (scene.nodes.length === 0 && scene.documentSize[0] === 0 && scene.documentSize[1] === 0) {
      setDocumentSize([split.width, split.height]);
    }
    // Each new layer lands on top: the visible one first, then the hidden ones so that depth
    // sits directly above it, as Create Depth Map's does.
    const ids = [visible, ...hidden.reverse()].map(({ bitmap, ...layer }) => {
      const id = addPixelNode({ ...layer, sourceSize: [split.width, split.height] });
      sources.set(id, bitmap as ImageBitmap);
      sources.useSourceMissingStore.getState().clear(id);
      return id;
    });
    return ids[0] as string;
  } finally {
    endTransaction();
  }
}

/** Puts one PNG where its layer will find it, and answers the layer's source path. */
async function keep(
  plane: ExrPlane,
  png: Uint8Array,
  projectPath: string | null,
  deps: ExrDeps,
): Promise<string> {
  const kind = plane === 'depth' ? 'depth' : 'images';
  const fileName = `${deps.newId()}.png`;
  if (projectPath === null) {
    const pending = pendingPathFor(kind, fileName);
    deps.keepPending(pending, png);
    return pending;
  }
  await deps.mkdir(besideDir(projectPath, kind), { recursive: true });
  await deps.writeFile(`${besideDir(projectPath, kind)}/${fileName}`, png);
  return besideRelativePath(projectPath, kind, fileName);
}
