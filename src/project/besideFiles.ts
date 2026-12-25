import { getPending } from '@/project/pendingFiles';
import { filenameOf, resolveSourcePath } from '@/project/resolvePath';
import { useSceneStore } from '@/scene/store';
import { beginTransaction, endTransaction } from '@/scene/transaction';
import { isPixelNode } from '@/scene/types';

/**
 * The PNGs a project's layers keep beside its file: `<project>.depth/` for depth maps (Epic 17
 * story 5, and an imported EXR's depth), `<project>.images/` for an imported EXR's picture and
 * mask. Not in `<project>.baked/`, which `writeBakedSidecar` sweeps clean of anything that isn't
 * a locked layer's bake. A layer's `sourcePath` is relative to the project's folder, like any
 * source kept beside the project (image-source.md).
 */
export type BesideKind = 'depth' | 'images';

export const besideDir = (projectPath: string, kind: BesideKind): string =>
  `${projectPath}.${kind}`;

export const besideRelativePath = (
  projectPath: string,
  kind: BesideKind,
  fileName: string,
): string => `${filenameOf(projectPath)}.${kind}/${fileName}`;

/** The placeholder source path of a file made before the first Save. */
export const pendingPathFor = (kind: BesideKind, fileName: string): string =>
  `pending://${kind}/${fileName}`;

/** The file-system edges this needs: a subset of `ProjectIoDeps`, so `io.ts` passes its own. */
export interface BesideFileDeps {
  readFile: (path: string) => Promise<Uint8Array>;
  writeFile: (path: string, bytes: Uint8Array) => Promise<void>;
  mkdir: (path: string, options?: { recursive?: boolean }) => Promise<void>;
}

const lastSegment = (path: string): string => path.slice(path.lastIndexOf('/') + 1);

const PENDING = /^pending:\/\/(depth|images)\//;
/** A relative `<name>.depth/<file>.png` or `<name>.images/<file>.png`: what saved layers point at. */
const BESIDE_SOURCE = /^[^/]+\.(depth|images)\/[^/]+\.png$/;

/**
 * After a save (`projectDocumentEvents().saved`): put every such file where the saved project
 * expects it.
 *
 * - A layer still holding a pending file (made in an Untitled document) gets its bytes written
 *   to `<project>.<kind>/<file>.png` and its `sourcePath` pointed there. The held bytes stay:
 *   undoing that repoint (or the layer's creation) leaves the placeholder path and needs them.
 * - On a Save As that moves the project (another folder or name), each file is copied into the
 *   new `<project>.<kind>/`, so the paths keep working; the old files are left where they are.
 *
 * Each repoint is a real edit, inside one gesture so all of them are one undo step (as
 * `recheckRelativeSources` is). One file failing doesn't stop the rest. Answers whether any
 * layer was repointed, so the caller writes the document again (a file saved before the repoint
 * still names `pending://`), and the first error, for the caller's toast.
 */
export async function settleBesideFiles(
  previous: string | null,
  path: string,
  deps: BesideFileDeps,
): Promise<{ repointed: boolean; error?: unknown }> {
  const nodes = useSceneStore.getState().scene.nodes;
  const moved = previous !== null && previous !== path;
  const repoints: Array<[id: string, sourcePath: string]> = [];
  let firstError: unknown;
  const made = new Set<BesideKind>();

  const writeTo = async (kind: BesideKind, fileName: string, bytes: Uint8Array) => {
    if (!made.has(kind)) {
      await deps.mkdir(besideDir(path, kind), { recursive: true });
      made.add(kind);
    }
    await deps.writeFile(`${besideDir(path, kind)}/${fileName}`, bytes);
  };

  for (const node of nodes) {
    if (!isPixelNode(node)) continue;
    try {
      const pending = PENDING.exec(node.sourcePath)?.[1] as BesideKind | undefined;
      const beside = BESIDE_SOURCE.exec(node.sourcePath)?.[1] as BesideKind | undefined;
      if (pending) {
        const bytes = getPending(node.sourcePath);
        if (!bytes) continue; // already dropped: the layer stays flagged missing
        const fileName = lastSegment(node.sourcePath);
        await writeTo(pending, fileName, bytes);
        repoints.push([node.id, besideRelativePath(path, pending, fileName)]);
      } else if (moved && beside) {
        const fileName = lastSegment(node.sourcePath);
        const was = resolveSourcePath(node.sourcePath, previous);
        const next = besideRelativePath(path, beside, fileName);
        const now = resolveSourcePath(next, path);
        if (was.kind !== 'file' || now.kind !== 'file' || was.absPath === now.absPath) continue;
        await writeTo(beside, fileName, await deps.readFile(was.absPath));
        if (next !== node.sourcePath) repoints.push([node.id, next]);
      }
    } catch (err) {
      firstError ??= err;
    }
  }

  if (repoints.length > 0) {
    beginTransaction();
    try {
      for (const [id, sourcePath] of repoints) {
        useSceneStore.getState().setPixelSource(id, sourcePath);
      }
    } finally {
      endTransaction();
    }
  }
  return {
    repointed: repoints.length > 0,
    ...(firstError !== undefined ? { error: firstError } : {}),
  };
}
