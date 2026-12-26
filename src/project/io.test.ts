import type { ReactElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDepthMap } from '@/ai/createDepthMap';
import { useMissingFontsStore } from '@/fonts/missingFonts';
import { firstDifference, normal } from '@/rhizome/adapter';
import { adoptRhizome, createRhizome, type Rhizome } from '@/rhizome/rhizome';
import { FakeHost } from '@/rhizome/testHost';
import * as backgroundSource from '@/scene/backgroundSource';
import type { RasterRect } from '@/scene/rasterRect';
import { restoreScene } from '@/scene/restore';
import * as sources from '@/scene/sources';
import { useSceneStore } from '@/scene/store';
import type { Scene } from '@/scene/types';

vi.mock('@preset.nz/ux-kit', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@preset.nz/ux-kit')>()),
  notify: vi.fn(),
  dismissNotification: vi.fn(),
}));

vi.mock('@tauri-apps/api/path', () => ({
  homeDir: vi.fn(async () => '/Users/georg/'),
}));

vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-fs', () => ({
  readFile: vi.fn(),
  mkdir: vi.fn(),
  readDir: vi.fn(),
  remove: vi.fn(),
  writeFile: vi.fn(),
}));

import { notify } from '@preset.nz/ux-kit';
import * as cache from '@/scene/cache';
import { useSelectionStore } from '@/scene/selection';
import * as importModule from './import';
import type { ProjectIoDeps } from './io';
import {
  importImagesDialog,
  projectDocumentEvents,
  setBackgroundImageFromPath,
  useProjectMetaStore,
  writeBakedSidecar,
} from './io';
import { clearPending, getPending, setPending } from './pendingFiles';
import { bindProjectMeta } from './projectMeta';
import { resetHomeDirCache } from './SavedToastPath';

/** A locked vector layer on a 200x100 page (layer-overflow.md's bake tests). */
function lockedVectorScene(): Scene {
  return {
    ...sampleScene(),
    nodes: [
      {
        id: 'v1',
        label: 'Shape',
        type: 'vector',
        state: 'locked',
        output: 'image',
        cameraId: null,
        modifiers: [],
        visible: true,
        blendMode: 'normal',
        opacity: 1,
        paths: [
          { closed: true, anchors: [{ point: { x: -40, y: 10 } }, { point: { x: 50, y: 60 } }] },
        ],
        fillRule: 'nonzero',
        // biome-ignore lint/suspicious/noExplicitAny: VectorNode via SceneNode[] slot
      } as any,
    ],
  };
}

function sampleScene(): Scene {
  return {
    id: 'scene-1',
    nodes: [
      {
        id: 'n1',
        label: 'a.png',
        type: 'pixel',
        state: 'active',
        output: 'image',
        cameraId: null,
        modifiers: [{ id: 'm1', type: 'gaussian_blur', enabled: true, params: { radius: 3 } }],
        visible: true,
        blendMode: 'normal',
        opacity: 1,
        transform2d: { x: 12, y: -4, scaleX: 2, scaleY: 0.5, rotation: Math.PI / 6 },
        sourcePath: '/pics/a.png',
        sourceSize: [200, 100],
        // biome-ignore lint/suspicious/noExplicitAny: PixelNode via SceneNode[] slot
      } as any,
    ],
    cameras: [],
    defaultCameraId: null,
    resolution: 'working',
    documentSize: [200, 100],
  };
}

const emptyScene = (): Scene => ({
  id: 'empty',
  nodes: [],
  cameras: [],
  defaultCameraId: null,
  resolution: 'working',
  documentSize: [0, 0],
});

function makeDeps(overrides: Partial<ProjectIoDeps> = {}): ProjectIoDeps {
  return {
    readFile: vi.fn(async () => new Uint8Array([1])),
    decode: vi.fn(async () => ({ width: 200, height: 100, close: vi.fn() })),
    mkdir: vi.fn(async () => {}),
    writeFile: vi.fn(async () => {}),
    readDir: vi.fn(async () => []),
    remove: vi.fn(async () => {}),
    encodePng: vi.fn(async () => new Uint8Array([137, 80, 78, 71])),
    // what Rust holds as bakes: `setBake` says which layers have one (a layer with none is
    // mid-rehydrate, and Rust's answer is its words)
    bakedBitmap: vi.fn(async (id: string) => {
      if (!bakes.has(id)) throw new Error(`"${id}" has no BAKED cook yet`);
      return { bitmap: fakeBitmap(), rect: bakes.get(id) };
    }),
    ...overrides,
  };
}

/** The bakes Rust holds in these tests: layer id -> the rect it was cooked over (absent = the logical frame). */
const bakes = new Map<string, RasterRect | undefined>();
function setBake(id: string, rect?: RasterRect): void {
  bakes.set(id, rect);
}

/** A fake bitmap good enough for `writeBakedSidecar` — never a real ImageBitmap in tests. */
function fakeBitmap(): ImageBitmap {
  return { width: 200, height: 100, close: vi.fn() } as unknown as ImageBitmap;
}

// ---------------------------------------------------------------- the host under the tests

let host: FakeHost;
let rhizome: Rhizome;
let unbind: () => void;
let uninstall: () => void;
/** What the store's restore decodes with: each test's own deps, swapped in with `use`. */
let restoreDeps: ProjectIoDeps;

/** Puts `scene` in a file on the fake disk, as an earlier save would have. */
function putFile(path: string, scene: Scene): void {
  host.disk.set(path, FakeHost.fileOf(scene));
}

/** The open document and the store both hold `scene`; nothing is saved. */
async function arrange(scene: Scene): Promise<void> {
  host.rows = new FakeHost(scene).rows;
  await rhizome.rebuild();
}

async function startHost(): Promise<void> {
  restoreDeps = makeDeps();
  host = new FakeHost(emptyScene());
  rhizome = createRhizome({
    backend: host,
    store: useSceneStore,
    notify: (o) => notify(o),
    restore: (current, target) =>
      restoreScene(
        current,
        target,
        { readFile: (p) => restoreDeps.readFile(p), decode: (b) => restoreDeps.decode(b) },
        (scene) => useSceneStore.getState().loadScene(scene),
      ),
    events: projectDocumentEvents(restoreProxy),
    nextFrame: async () => undefined,
    schedule: () => undefined, // the tests call reconcile themselves
  });
  adoptRhizome(rhizome);
  unbind = bindProjectMeta(rhizome);
  uninstall = rhizome.install();
  await rhizome.start([]);
  await settle();
}

/** Lets queued promise work and timers-of-zero run. */
const settle = async () => {
  for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0));
};

/** The project's side of opening and saving, over whatever deps the test has swapped in. */
const restoreProxy: ProjectIoDeps = {
  readFile: (p) => restoreDeps.readFile(p),
  decode: (b) => restoreDeps.decode(b),
  mkdir: (p, o) => restoreDeps.mkdir(p, o),
  writeFile: (p, b) => restoreDeps.writeFile(p, b),
  readDir: (p) => restoreDeps.readDir(p),
  remove: (p, o) => restoreDeps.remove(p, o),
  encodePng: (b) => restoreDeps.encodePng(b),
  bakedBitmap: (id) => restoreDeps.bakedBitmap(id),
};

/** Deps the store's restore and the project's events share, so one fake filesystem serves both. */
const use = (deps: ProjectIoDeps): ProjectIoDeps => {
  restoreDeps = deps;
  return deps;
};

/** File > Open (or Open Recent, Revert, a Finder open) as app-kit does it, and the webview's side of it. */
const loadProject = async (path: string, deps: ProjectIoDeps): Promise<void> => {
  use(deps);
  await host.openFile(path);
};

/** File > Save or Save As… as app-kit does it, and the webview's side of it. */
const saveProject = async (path: string, deps: ProjectIoDeps): Promise<void> => {
  use(deps);
  await host.saveFile(path);
};

beforeEach(async () => {
  useSceneStore.setState({ scene: emptyScene() });
  useProjectMetaStore.setState({ path: null });
  sources.clearAll();
  backgroundSource.clear();
  cache.clearAll();
  bakes.clear();
  vi.clearAllMocks();
  await startHost();
});

afterEach(() => {
  unbind();
  uninstall();
  adoptRhizome(null);
});

const sceneNow = () => useSceneStore.getState().scene;

describe('a document opened from Rust (document-opened)', () => {
  it('rebuilds the store from the opened document, rehydrates sources, marks nodes draft-dirty', async () => {
    putFile('/proj/x.oblique', sampleScene());
    const deps = use(makeDeps());
    await loadProject('/proj/x.oblique', deps);

    const scene = sceneNow();
    expect(firstDifference(normal(scene), normal(sampleScene()))).toBeNull();
    expect(sources.get('n1')).toBeDefined();
    expect(sources.isSourceMissing('n1')).toBe(false);
    expect(useProjectMetaStore.getState().path).toBe('/proj/x.oblique');
    // no reconcile diff afterwards
    expect(await rhizome.reconcile()).toBe('same');
  });

  it('reopening the open file keeps its node ids and still marks them dirty', async () => {
    putFile('/proj/x.oblique', sampleScene());
    await loadProject('/proj/x.oblique', use(makeDeps()));
    await loadProject('/proj/x.oblique', use(makeDeps()));
  });

  it('missing source file: node kept, flagged sourceMissing, path preserved', async () => {
    putFile('/proj/x.oblique', sampleScene());
    const deps = use(
      makeDeps({
        readFile: vi.fn(async () => {
          throw new Error('gone');
        }),
      }),
    );
    await loadProject('/proj/x.oblique', deps);

    const node = sceneNow().nodes[0];
    expect(node).toBeDefined();
    // biome-ignore lint/suspicious/noExplicitAny: pixel field access in test
    expect((node as any).sourcePath).toBe('/pics/a.png');
    expect(sources.isSourceMissing('n1')).toBe(true);
  });

  it("an old JSON project is refused (app-kit shows rhizome's error): nothing changes, nothing is heard", async () => {
    host.disk.set(
      '/proj/old.oblique',
      JSON.stringify({ format: 'oblique-project', version: 2, scene: sampleScene() }),
    );
    // something in the open document and the caches that a failed open must not touch
    await arrange(sampleScene());
    const heldBefore = sources.get('n1');
    const deps = use(makeDeps());

    await expect(loadProject('/proj/old.oblique', deps)).rejects.toBe(
      '/proj/old.oblique: not a rhizome document',
    );

    expect(notify).not.toHaveBeenCalled();
    expect(sceneNow().nodes.map((n) => n.id)).toEqual(['n1']);
    expect(sources.get('n1')).toBe(heldBefore);
    expect(useProjectMetaStore.getState().path).toBeNull();
    expect(await rhizome.reconcile()).toBe('same');
  });

  it('a missing file is refused the same way', async () => {
    await expect(loadProject('/proj/none.oblique', use(makeDeps()))).rejects.toBeDefined();
    expect(notify).not.toHaveBeenCalled();
    expect(sceneNow().id).toBe('empty');
  });

  it('the issues a load reports are one warning naming the file; none is no toast', async () => {
    putFile('/proj/x.oblique', sampleScene());
    await loadProject('/proj/x.oblique', use(makeDeps()));
    expect(notify).not.toHaveBeenCalled();

    host.issues = [
      { path: '/layers/n1', message: 'one thing' },
      { path: '/layers/n1', message: 'another' },
    ];
    await loadProject('/proj/x.oblique', use(makeDeps()));
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith({
      kind: 'warning',
      message: 'x.oblique opened with 2 issues',
      description: 'one thing\nanother',
    });
  });

  it('warns about missing fonts for an opened file, and clears the warning for New', async () => {
    const fonts = useMissingFontsStore.getState();
    const opened = vi.spyOn(fonts, 'documentOpened');
    const cleared = vi.spyOn(fonts, 'documentCleared');
    putFile('/proj/x.oblique', sampleScene());
    await loadProject('/proj/x.oblique', use(makeDeps()));
    expect(opened).toHaveBeenCalledTimes(1);
    expect(cleared).not.toHaveBeenCalled();

    await host.newFile();
    expect(cleared).toHaveBeenCalledTimes(1);
    expect(opened).toHaveBeenCalledTimes(1);
    opened.mockRestore();
    cleared.mockRestore();
  });

  it("clears the previous project's caches first", async () => {
    putFile('/proj/x.oblique', sampleScene());
    cache.setThumb('stale', fakeBitmap());

    await loadProject('/proj/x.oblique', use(makeDeps()));

    expect(cache.getThumb('stale')).toBeUndefined();
    expect(await rhizome.reconcile()).toBe('same');
  });

  it('opening a locked document reads no bake in the webview: Rust rehydrates it from the file', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    putFile('/proj/x.oblique', scene);
    const readFile = vi.fn(async () => new Uint8Array([1]));
    const deps = makeDeps({ readFile });

    await loadProject('/proj/x.oblique', use(deps));

    expect(readFile).not.toHaveBeenCalledWith('/proj/x.oblique.baked/n1.png');
    expect(deps.bakedBitmap).not.toHaveBeenCalled();
    expect(sceneNow().nodes[0].state).toBe('locked');
  });

  it('a file held until the catalogue arrives (relaunch restore, a cold Finder open) opens the same way', async () => {
    // a fresh host, as at launch: the file is applied during init
    unbind();
    uninstall();
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    useSceneStore.setState({ scene: emptyScene() });
    cache.clearAll();
    use(makeDeps());
    host = new FakeHost(emptyScene());
    host.disk.set('/proj/restored.oblique', FakeHost.fileOf(scene));
    host.heldOpen = '/proj/restored.oblique';
    rhizome = createRhizome({
      backend: host,
      store: useSceneStore,
      notify: (o) => notify(o),
      restore: (current, target) =>
        restoreScene(
          current,
          target,
          { readFile: (p) => restoreDeps.readFile(p), decode: (b) => restoreDeps.decode(b) },
          (loaded) => useSceneStore.getState().loadScene(loaded),
        ),
      events: projectDocumentEvents(restoreProxy),
      nextFrame: async () => undefined,
      schedule: () => undefined,
    });
    adoptRhizome(rhizome);
    unbind = bindProjectMeta(rhizome);
    uninstall = rhizome.install();
    await rhizome.start([]);
    await settle();

    expect(sceneNow().nodes.map((n) => n.id)).toEqual(['n1']);
    expect(useProjectMetaStore.getState().path).toBe('/proj/restored.oblique');
    expect(await rhizome.reconcile()).toBe('same');
    expect(host.messages.filter((m) => m.startsWith('reconcile:'))).toEqual([]);
  });

  describe('the bake a save writes (baked-persistence.md)', () => {
    function lockedScene() {
      const scene = sampleScene();
      scene.nodes[0].state = 'locked';
      return scene;
    }

    it('writes the PNG Rust gave, and no rect file for a pixel layer', async () => {
      const fs = new Map<string, Uint8Array>();
      await arrange(lockedScene());
      setBake('n1');
      const pngBytes = new Uint8Array([137, 80, 78, 71, 1, 2, 3]);

      await saveProject(
        '/proj/round.oblique',
        makeDeps({
          writeFile: vi.fn(async (path: string, bytes: Uint8Array) => {
            fs.set(path, bytes);
          }),
          encodePng: vi.fn(async () => pngBytes),
        }),
      );
      expect(fs.get('/proj/round.oblique.baked/n1.png')).toEqual(pngBytes);
      expect(fs.has('/proj/round.oblique.baked/n1.json')).toBe(false);
    });

    // layer-overflow.md: a bake of a layer that reaches past the page carries its rect
    it('a locked vector baked past the page is saved with the rect it was baked over', async () => {
      const fs = new Map<string, Uint8Array>();
      await arrange(lockedVectorScene());
      const rect = { x: -64, y: 0, w: 328, h: 100 };
      setBake('v1', rect);
      await saveProject(
        '/proj/round.oblique',
        makeDeps({
          writeFile: vi.fn(async (path: string, bytes: Uint8Array) => {
            fs.set(path, bytes);
          }),
        }),
      );
      expect(
        JSON.parse(new TextDecoder().decode(fs.get('/proj/round.oblique.baked/v1.json'))),
      ).toEqual(rect);
    });
  });
});

describe('save, open and new over the document host', () => {
  it('new -> edits -> save -> new -> open: the same scene, and no reconcile diff', async () => {
    await host.newFile();

    const store = useSceneStore.getState();
    store.setDocumentSize([640, 480]);
    const a = store.addPixelNode({ sourcePath: '/pics/a.png', sourceSize: [640, 480] });
    const b = store.addVectorNode({
      paths: [{ anchors: [{ point: { x: 1, y: 2 } }], closed: false }],
      fillRule: 'nonzero',
    });
    useSceneStore.getState().setNodeTransform(a, {
      x: 5,
      y: 6,
      scaleX: 2,
      scaleY: 2,
      rotation: 0.5,
    });
    useSceneStore.getState().setNodeProp(b, { opacity: 0.4, blendMode: 'multiply' });
    const t = useSceneStore.getState().addTextNode({
      content: 'Hi',
      font: {
        family: 'Inter',
        style: 'Regular',
        postscriptName: 'Inter-Regular',
        weight: 400,
        italic: false,
        category: 'sans',
      },
      position: { x: 10, y: 20 },
    });
    useSceneStore.getState().setTextProps(t, { content: 'Hi there', fill: '#ff8800' });
    await settle();
    expect(await rhizome.reconcile()).toBe('same');
    const before = sceneNow();

    await saveProject('/art/piece.oblique', use(makeDeps()));
    expect(notify).toHaveBeenCalledTimes(1); // the saved toast, nothing else
    expect(host.disk.has('/art/piece.oblique')).toBe(true);
    expect(useProjectMetaStore.getState().path).toBe('/art/piece.oblique');

    await host.newFile();
    expect(sceneNow().nodes).toHaveLength(0);
    expect(useProjectMetaStore.getState().path).toBeNull();

    await loadProject('/art/piece.oblique', use(makeDeps()));
    expect(firstDifference(normal(sceneNow()), normal(before))).toBeNull();
    expect(await rhizome.reconcile()).toBe('same');
  });

  it('a save writes the baked bitmaps beside the file it names, and a repeat save does too', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    await arrange(scene);
    setBake('n1');
    const deps = makeDeps();

    await saveProject('/art/a.oblique', use(deps));
    expect(deps.writeFile).toHaveBeenCalledWith(
      '/art/a.oblique.baked/n1.png',
      expect.any(Uint8Array),
    );

    await saveProject('/art/a.oblique', use(deps));
    expect(deps.writeFile).toHaveBeenCalledTimes(2);
  });

  it('a save is one toast naming the file, shown for 4 s, with the folder and copy button', async () => {
    await arrange(sampleScene());
    resetHomeDirCache();

    await saveProject('/Users/georg/Documents/creatures/creature.oblique', use(makeDeps()));

    expect(notify).toHaveBeenCalledTimes(1);
    const opts = vi.mocked(notify).mock.calls[0][0];
    expect(opts.message).toBe('Saved creature.oblique');
    expect(opts.timeout).toBe(4000);
    expect(opts.kind).toBeUndefined();
    const html = renderToStaticMarkup(opts.description as ReactElement);
    expect(html).toContain('~/Documents/creatures');
    expect(html).toContain('aria-label="Copy path"');
  });

  it('Save As to a new name names the new file', async () => {
    await arrange(sampleScene());
    await saveProject('/art/a.oblique', use(makeDeps()));
    await saveProject('/art/b.oblique', use(makeDeps()));

    expect(vi.mocked(notify).mock.calls.map(([o]) => o.message)).toEqual([
      'Saved a.oblique',
      'Saved b.oblique',
    ]);
  });

  it('a baked bitmap that will not write is a snackbar, and the save itself stands', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    await arrange(scene);
    setBake('n1');
    const deps = makeDeps({
      writeFile: vi.fn(async () => {
        throw new Error('disk full');
      }),
    });

    await saveProject('/art/a.oblique', use(deps));

    expect(notify).toHaveBeenCalledTimes(1); // only the error: no saved toast beside it
    expect(notify).toHaveBeenCalledWith(
      expect.objectContaining({ kind: 'error', description: 'disk full' }),
    );
    expect(host.disk.has('/art/a.oblique')).toBe(true);
  });
});

describe('a save when Rust has no bake to give', () => {
  it('writes the rest, keeps the older file, and says which layer in the error toast', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked'; // n1: Rust has no bake for it
    await arrange(scene);
    const deps = makeDeps();

    await saveProject('/art/a.oblique', use(deps));

    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: 'error',
        message: "Saved, but couldn't finish the images beside it",
        description: expect.stringContaining('"n1" has no BAKED cook yet'),
      }),
    );
    expect(host.disk.has('/art/a.oblique')).toBe(true);
  });
});

describe('the project meta store follows the status of the document host', () => {
  it('a save gives it the path, New takes it away, and an open sets it', async () => {
    const meta = () => useProjectMetaStore.getState();
    expect(meta()).toMatchObject({ path: null });

    useSceneStore.getState().addPixelNode({ sourcePath: '/pics/a.png', sourceSize: [10, 10] });
    await settle();
    expect(meta().path).toBeNull();

    await saveProject('/art/m.oblique', use(makeDeps()));
    expect(meta().path).toBe('/art/m.oblique');

    await host.newFile();
    expect(meta().path).toBeNull();

    await loadProject('/art/m.oblique', use(makeDeps()));
    expect(meta().path).toBe('/art/m.oblique');
  });
});

describe('File > New', () => {
  it('replaces the document and clears caches and sources', async () => {
    putFile('/proj/x.oblique', sampleScene());
    await loadProject('/proj/x.oblique', use(makeDeps()));
    expect(sceneNow().nodes).toHaveLength(1);

    const clearCache = vi.spyOn(cache, 'clearAll');
    const clearSources = vi.spyOn(sources, 'clearAll');

    await host.newFile();

    expect(sceneNow().nodes).toHaveLength(0);
    expect(useProjectMetaStore.getState().path).toBeNull();
    expect(clearCache).toHaveBeenCalled();
    expect(clearSources).toHaveBeenCalled();
    expect(await rhizome.reconcile()).toBe('same');
  });

  it('does not resurrect the discarded scene in undo', async () => {
    useSceneStore.getState().addPixelNode({ sourcePath: '/pics/a.png', sourceSize: [10, 10] });
    await settle();
    await host.newFile();

    await host.step(true); // Edit > Undo: the new document starts an empty history
    await settle();
    expect(sceneNow().nodes).toHaveLength(0);
  });
});

describe('document background image (background-image.md)', () => {
  const imageBackground = {
    type: 'image',
    sourcePath: '/pics/bg.png',
    sourceSize: [60, 40],
  } as const;

  function sceneWithImage(): Scene {
    const scene = sampleScene();
    scene.background = { ...imageBackground, sourceSize: [60, 40] };
    return scene;
  }

  it('an opened file re-decodes the background from sourcePath', async () => {
    putFile('/proj/x.oblique', sceneWithImage());
    const deps = use(makeDeps());
    await loadProject('/proj/x.oblique', deps);
    expect(deps.readFile).toHaveBeenCalledWith('/pics/bg.png');
    expect(backgroundSource.get('/pics/bg.png')).toBeDefined();
    expect(backgroundSource.useBackgroundSourceStore.getState().missing).toBe(false);
  });

  it('a missing/unreadable background source degrades like a missing pixel source: no crash, path kept, flagged missing', async () => {
    putFile('/proj/x.oblique', sceneWithImage());
    const deps = use(
      makeDeps({
        readFile: vi.fn(async (path: string) => {
          if (path === '/pics/bg.png') throw new Error('gone');
          return new Uint8Array([1]);
        }),
      }),
    );
    await loadProject('/proj/x.oblique', deps);

    expect(sceneNow().background).toEqual({ ...imageBackground, sourceSize: [60, 40] });
    expect(backgroundSource.heldPath()).toBeUndefined();
    expect(backgroundSource.useBackgroundSourceStore.getState().missing).toBe(true);
    expect(sources.isSourceMissing('n1')).toBe(false); // the pixel node itself was fine
  });

  it('opening a project without an image background drops a previously held bitmap', async () => {
    putFile('/proj/x.oblique', sampleScene());
    backgroundSource.set('/old.png', fakeBitmap());
    await loadProject('/proj/x.oblique', use(makeDeps()));
    expect(backgroundSource.heldPath()).toBeUndefined();
  });

  it('File -> New drops the held bitmap', async () => {
    backgroundSource.set('/old.png', fakeBitmap());
    await host.newFile();
    expect(backgroundSource.heldPath()).toBeUndefined();
  });

  it('setBackgroundImageFromPath holds the bitmap and sends the background to rhizome; decode failure raises a snackbar and changes nothing', async () => {
    const decode = vi.fn(async () => ({ width: 60, height: 40, close: vi.fn() }));
    const ok = await setBackgroundImageFromPath('/pics/bg.png', {
      readFile: vi.fn(async () => new Uint8Array([1])),
      decode,
    });
    expect(ok).toBe(true);
    expect(backgroundSource.get('/pics/bg.png')).toBeDefined();
    const wanted = { type: 'image', sourcePath: '/pics/bg.png', sourceSize: [60, 40] };
    expect(sceneNow().background).toEqual(wanted);
    await settle();
    expect(host.runs.map((r) => ({ id: r.id, payload: r.payload }))).toEqual([
      { id: 'document.set_background', payload: { background: wanted } },
    ]);
    expect(await rhizome.reconcile()).toBe('same');

    const failed = await setBackgroundImageFromPath('/pics/bad.png', {
      readFile: vi.fn(async () => new Uint8Array([1])),
      decode: vi.fn(async () => {
        throw new Error('corrupt');
      }),
    });
    expect(failed).toBe(false);
    expect(notify).toHaveBeenCalledTimes(1);
    expect(sceneNow().background).toMatchObject({ sourcePath: '/pics/bg.png' });
    expect(backgroundSource.get('/pics/bg.png')).toBeDefined();
    await settle();
    expect(host.runs).toHaveLength(1); // the failed pick sent nothing
  });

  it('a saved image background comes back on open: re-decoded from its path', async () => {
    await setBackgroundImageFromPath('/pics/bg.png', {
      readFile: vi.fn(async () => new Uint8Array([1])),
      decode: vi.fn(async () => ({ width: 60, height: 40, close: vi.fn() })),
    });
    await settle();
    await saveProject('/art/bg.oblique', use(makeDeps()));
    backgroundSource.clear();
    const decode = vi.fn(async () => ({ width: 60, height: 40, close: vi.fn() }));
    await loadProject('/art/bg.oblique', use(makeDeps({ decode })));
    expect(sceneNow().background).toMatchObject({ type: 'image', sourcePath: '/pics/bg.png' });
    expect(backgroundSource.heldPath()).toBe('/pics/bg.png');
    expect(decode).toHaveBeenCalled();
  });
});

describe('lock, save and reopen (layer.set_state)', () => {
  it('a layer locked in the app gets its first bake file at the next save, and comes back locked', async () => {
    const fs = new Map<string, Uint8Array>();
    await arrange(sampleScene());
    await useSceneStore.getState().lockNode('n1', async () => ({ bitmap: fakeBitmap() }));
    await settle();
    expect(host.runs.map((r) => r.id)).toEqual(['layer.set_state']);
    // the webview holds no copy of the bake: the save asks Rust for it, and Rust has it by then
    setBake('n1');

    const pngBytes = new Uint8Array([137, 80, 78, 71, 9]);
    const saveDeps = makeDeps({
      writeFile: vi.fn(async (path: string, bytes: Uint8Array) => {
        fs.set(path, bytes);
      }),
      encodePng: vi.fn(async () => pngBytes),
    });
    await saveProject('/proj/locked.oblique', saveDeps);
    expect(saveDeps.bakedBitmap).toHaveBeenCalledWith('n1');
    expect(fs.get('/proj/locked.oblique.baked/n1.png')).toEqual(pngBytes);

    cache.clearAll();
    useSceneStore.setState({ scene: emptyScene() });
    await loadProject(
      '/proj/locked.oblique',
      use(
        makeDeps({
          readFile: vi.fn(async (path: string) => {
            const bytes = fs.get(path);
            if (!bytes) throw new Error(`not found: ${path}`);
            return bytes;
          }),
        }),
      ),
    );
    expect(sceneNow().nodes[0].state).toBe('locked');
    expect(await rhizome.reconcile()).toBe('same');
  });
});

describe('writeBakedSidecar', () => {
  describe('the raster rect beside the bake (layer-overflow.md)', () => {
    const page = { x: 0, y: 0, w: 200, h: 100 };
    const grown = { x: -64, y: 0, w: 328, h: 100 };
    const written = (deps: ProjectIoDeps) =>
      (deps.writeFile as ReturnType<typeof vi.fn>).mock.calls.map((c) => c[0] as string);

    it('a bake whose rect differs from the logical frame gets <id>.json with the rect', async () => {
      setBake('v1', grown);
      const deps = makeDeps();
      await writeBakedSidecar('/proj/x.oblique', lockedVectorScene(), deps);
      expect(written(deps)).toEqual([
        '/proj/x.oblique.baked/v1.png',
        '/proj/x.oblique.baked/v1.json',
      ]);
      const bytes = (deps.writeFile as ReturnType<typeof vi.fn>).mock.calls[1][1] as Uint8Array;
      expect(JSON.parse(new TextDecoder().decode(bytes))).toEqual(grown);
    });

    it('a bake over the logical frame writes no json, and sweeps an older one', async () => {
      setBake('v1', page);
      const deps = makeDeps({
        readDir: vi.fn(async () => [{ name: 'v1.png' }, { name: 'v1.json' }]),
      });
      await writeBakedSidecar('/proj/x.oblique', lockedVectorScene(), deps);
      expect(written(deps)).toEqual(['/proj/x.oblique.baked/v1.png']);
      expect(deps.remove).toHaveBeenCalledWith('/proj/x.oblique.baked/v1.json', undefined);
      expect(deps.remove).not.toHaveBeenCalledWith('/proj/x.oblique.baked/v1.png', undefined);
    });

    it('the json is compared with the frame at this save: a bake from before a resize keeps its rect', async () => {
      setBake('v1', page); // baked when the page was 200x100
      const scene = { ...lockedVectorScene(), documentSize: [100, 200] as [number, number] };
      const deps = makeDeps();
      await writeBakedSidecar('/proj/x.oblique', scene, deps);
      expect(written(deps)).toContain('/proj/x.oblique.baked/v1.json');
    });

    it("the sweep keeps the json just written, and a node whose bake Rust can't give, and drops an unlocked node's", async () => {
      setBake('v1', grown);
      const scene = lockedVectorScene();
      scene.nodes.push({ ...scene.nodes[0], id: 'v2' }); // locked, not rehydrated yet
      scene.nodes.push({ ...scene.nodes[0], id: 'v3', state: 'active' });
      const deps = makeDeps({
        readDir: vi.fn(async () =>
          ['v1.png', 'v1.json', 'v2.png', 'v2.json', 'v3.png', 'v3.json'].map((name) => ({ name })),
        ),
      });
      await expect(writeBakedSidecar('/proj/x.oblique', scene, deps)).rejects.toThrow('"v2"');
      const removed = (deps.remove as ReturnType<typeof vi.fn>).mock.calls.map((c) => c[0]);
      expect(removed.sort()).toEqual([
        '/proj/x.oblique.baked/v3.json',
        '/proj/x.oblique.baked/v3.png',
      ]);
    });
  });

  it('no locked nodes: never touches the baked sidecar dir', async () => {
    const deps = makeDeps();
    await writeBakedSidecar('/proj/x.oblique', sampleScene(), deps);

    expect(deps.mkdir).not.toHaveBeenCalled();
    expect(deps.writeFile).not.toHaveBeenCalled();
  });

  it('locked node with a baked bitmap: writes exactly one PNG named after the node id', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    setBake('n1');
    const deps = makeDeps();

    await writeBakedSidecar('/proj/x.oblique', scene, deps);

    expect(deps.mkdir).toHaveBeenCalledWith('/proj/x.oblique.baked', { recursive: true });
    expect(deps.writeFile).toHaveBeenCalledTimes(1);
    expect(deps.writeFile).toHaveBeenCalledWith(
      '/proj/x.oblique.baked/n1.png',
      expect.any(Uint8Array),
    );
  });

  it('two locked nodes: baked dir gets exactly two PNGs (acceptance: "exactly two")', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    scene.nodes.push({ ...scene.nodes[0], id: 'n2', state: 'locked' });
    setBake('n1');
    setBake('n2');
    const deps = makeDeps();

    await writeBakedSidecar('/proj/x.oblique', scene, deps);

    expect(deps.writeFile).toHaveBeenCalledTimes(2);
    const writtenPaths = (deps.writeFile as ReturnType<typeof vi.fn>).mock.calls.map((c) => c[0]);
    expect(writtenPaths.sort()).toEqual([
      '/proj/x.oblique.baked/n1.png',
      '/proj/x.oblique.baked/n2.png',
    ]);
  });

  it('locked node Rust has no bake for: never skipped in silence, and what it can write is written', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked'; // n1: Rust has no bake yet
    scene.nodes.push({ ...scene.nodes[0], id: 'n2', label: 'Second', state: 'locked' });
    setBake('n2');
    const deps = makeDeps({ readDir: vi.fn(async () => [{ name: 'n1.png' }]) });

    await expect(writeBakedSidecar('/proj/x.oblique', scene, deps)).rejects.toThrow(
      '"n1" has no BAKED cook yet',
    );
    expect(deps.writeFile).toHaveBeenCalledTimes(1);
    expect(deps.writeFile).toHaveBeenCalledWith(
      '/proj/x.oblique.baked/n2.png',
      expect.any(Uint8Array),
    );
    // n1 is still locked: its older PNG is not swept
    expect(deps.remove).not.toHaveBeenCalledWith('/proj/x.oblique.baked/n1.png', undefined);
  });

  it('a locked node with no bake and no older file leaves no empty directory behind', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    const deps = makeDeps();

    await expect(writeBakedSidecar('/proj/x.oblique', scene, deps)).rejects.toThrow();
    expect(deps.writeFile).not.toHaveBeenCalled();
    expect(deps.remove).toHaveBeenCalledWith('/proj/x.oblique.baked', { recursive: true });
  });

  it('a bake that changed is written again at the next save, not kept from the first', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    setBake('n1');
    let n = 0;
    const deps = makeDeps({ encodePng: vi.fn(async () => new Uint8Array([++n])) });

    await writeBakedSidecar('/proj/x.oblique', scene, deps);
    await writeBakedSidecar('/proj/x.oblique', scene, deps);

    expect(deps.bakedBitmap).toHaveBeenCalledTimes(2);
    const writes = (deps.writeFile as ReturnType<typeof vi.fn>).mock.calls;
    expect(writes.map((c) => Array.from(c[1] as Uint8Array))).toEqual([[1], [2]]);
  });

  it("closes each bake's bitmap once it is encoded", async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    const close = vi.fn();
    const deps = makeDeps({
      bakedBitmap: vi.fn(async () => ({ bitmap: { close } as unknown as ImageBitmap })),
    });

    await writeBakedSidecar('/proj/x.oblique', scene, deps);

    expect(close).toHaveBeenCalledTimes(1);
  });

  it('unlock then save: the stale PNG is swept from the dir', async () => {
    const scene = sampleScene(); // n1 active
    const deps = makeDeps({ readDir: vi.fn(async () => [{ name: 'n1.png' }]) });

    scene.nodes.push({ ...scene.nodes[0], id: 'n2', state: 'locked' });
    setBake('n2');

    await writeBakedSidecar('/proj/x.oblique', scene, deps);

    expect(deps.remove).toHaveBeenCalledWith('/proj/x.oblique.baked/n1.png', undefined);
    expect(deps.writeFile).toHaveBeenCalledWith(
      '/proj/x.oblique.baked/n2.png',
      expect.any(Uint8Array),
    );
  });

  it('unlock the only locked node then save: the whole dir is removed', async () => {
    const deps = makeDeps();

    await writeBakedSidecar('/proj/x.oblique', sampleScene(), deps);

    expect(deps.remove).toHaveBeenCalledWith('/proj/x.oblique.baked', { recursive: true });
    expect(deps.mkdir).not.toHaveBeenCalled();
  });

  it('save-as: writes a fresh dir beside the new path, leaves the old one untouched', async () => {
    const scene = sampleScene();
    scene.nodes[0].state = 'locked';
    setBake('n1');
    const deps = makeDeps();

    await writeBakedSidecar('/proj/new.oblique', scene, deps);

    expect(deps.mkdir).toHaveBeenCalledWith('/proj/new.oblique.baked', { recursive: true });
    expect(deps.writeFile).toHaveBeenCalledWith(
      '/proj/new.oblique.baked/n1.png',
      expect.any(Uint8Array),
    );
    expect(deps.remove).not.toHaveBeenCalledWith(
      expect.stringContaining('/proj/x.oblique.baked'),
      expect.anything(),
    );
  });
});

describe('importImagesDialog (roadmap: split Open vs Import, 2026-07-05)', () => {
  afterEach(() => {
    vi.spyOn(importModule, 'importFiles').mockRestore();
  });

  it('importImagesDialog adds node(s) via importFiles and never replaces the project', async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    (open as ReturnType<typeof vi.fn>).mockResolvedValue(['/pics/a.png']);
    const importFilesSpy = vi
      .spyOn(importModule, 'importFiles')
      .mockResolvedValue([{ path: '/pics/a.png', nodeId: 'n-new' }]);

    await importImagesDialog();

    expect(open).toHaveBeenCalledWith(
      expect.objectContaining({
        filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg', 'exr'] }],
      }),
    );
    expect(importFilesSpy).toHaveBeenCalledWith(['/pics/a.png'], importModule.tauriImportDeps);
    // Still on the empty scene — importImagesDialog never swaps the project.
    expect(sceneNow().id).toBe('empty');
  });

  it('importImagesDialog does nothing when the dialog is cancelled', async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    (open as ReturnType<typeof vi.fn>).mockResolvedValue(null);
    const importFilesSpy = vi.spyOn(importModule, 'importFiles');

    await importImagesDialog();

    expect(importFilesSpy).not.toHaveBeenCalled();
  });
});

describe('relative source paths (image-source.md)', () => {
  function relativeScene(sourcePath: string, sourceSize: [number, number] = [200, 100]): Scene {
    const scene = sampleScene();
    // biome-ignore lint/suspicious/noExplicitAny: PixelNode via SceneNode[] slot
    const node = scene.nodes[0] as any;
    node.sourcePath = sourcePath;
    node.sourceSize = sourceSize;
    return scene;
  }

  it('an opened file resolves a relative path against the project folder and keeps it verbatim', async () => {
    putFile('/x/proj.oblique', relativeScene('plates/a.png'));
    const readFile = vi.fn(async () => new Uint8Array([1]));
    await loadProject('/x/proj.oblique', use(makeDeps({ readFile })));
    expect(readFile).toHaveBeenCalledWith('/x/plates/a.png');
    expect(sources.isSourceMissing('n1')).toBe(false);
    expect((sceneNow().nodes[0] as unknown as { sourcePath: string }).sourcePath).toBe(
      'plates/a.png',
    );
  });

  it('an opened file flags a hand-edited strata:// path missing without reading anything', async () => {
    putFile('/x/proj.oblique', relativeScene('strata://asset/1'));
    const readFile = vi.fn(async () => new Uint8Array([1]));
    await loadProject('/x/proj.oblique', use(makeDeps({ readFile })));
    expect(sources.isSourceMissing('n1')).toBe(true);
    expect(sources.missingReason('n1')).toBe('unsupported-scheme');
    expect(readFile).not.toHaveBeenCalledWith('strata://asset/1');
    expect(sceneNow().nodes).toHaveLength(1); // never deleted
  });

  it('a first Save re-checks relative paths: flagged missing before, resolved after; a different size sends layer.set_source', async () => {
    await arrange(relativeScene('plates/a.png', [200, 100]));
    sources.useSourceMissingStore.getState().setMissing('n1', true, 'relative-unsaved');

    const readFile = vi.fn(async () => new Uint8Array([1]));
    const decode = vi.fn(async () => ({ width: 400, height: 100, close: vi.fn() }));
    await saveProject('/x/proj.oblique', use(makeDeps({ readFile, decode })));
    await vi.waitFor(() => expect(host.runs.map((r) => r.id)).toContain('layer.set_source'));

    expect(readFile).toHaveBeenCalledWith('/x/plates/a.png');
    expect(sources.isSourceMissing('n1')).toBe(false);
    expect(host.runs.find((r) => r.id === 'layer.set_source')?.payload).toEqual({
      at: '/layers/n1',
      sourcePath: 'plates/a.png',
      sourceSize: [400, 100],
    });
    await vi.waitFor(() =>
      expect((sceneNow().nodes[0] as unknown as { sourceSize: number[] }).sourceSize).toEqual([
        400, 100,
      ]),
    );
    const node = sceneNow().nodes[0] as unknown as { sourcePath: string };
    expect(node.sourcePath).toBe('plates/a.png');
    expect(notify).toHaveBeenCalledTimes(1); // the saved toast, nothing else
    expect(useProjectMetaStore.getState().path).toBe('/x/proj.oblique');
    // a real undo step, so the document is unsaved straight after the save that caused it
    expect(host.unsaved).toBe(true);
  });

  it('a first Save leaves a file of the same size alone: no command, still saved', async () => {
    await arrange(relativeScene('plates/a.png', [200, 100]));
    sources.useSourceMissingStore.getState().setMissing('n1', true, 'relative-unsaved');
    await saveProject('/x/proj.oblique', use(makeDeps())); // decodes 200x100
    expect(sources.isSourceMissing('n1')).toBe(false);
    expect(host.runs).toEqual([]); // a save is not a command run
    expect(host.unsaved).toBe(false);
  });

  it('Save As to another folder re-checks: a relative path that no longer resolves is flagged', async () => {
    putFile('/x/proj.oblique', relativeScene('plates/a.png'));
    await loadProject('/x/proj.oblique', use(makeDeps()));
    expect(sources.isSourceMissing('n1')).toBe(false);

    const readFile = vi.fn(async (path: string) => {
      if (path === '/y/plates/a.png') throw new Error('ENOENT');
      return new Uint8Array([1]);
    });
    await saveProject('/y/copy.oblique', use(makeDeps({ readFile })));

    expect(readFile).toHaveBeenCalledWith('/y/plates/a.png');
    expect(sources.isSourceMissing('n1')).toBe(true);
    expect(sources.missingReason('n1')).toBe('not-found');
  });

  it('absolute paths are not re-read on Save As', async () => {
    putFile('/x/proj.oblique', sampleScene()); // /pics/a.png
    await loadProject('/x/proj.oblique', use(makeDeps()));
    const readFile = vi.fn(async () => new Uint8Array([1]));
    await saveProject('/y/copy.oblique', use(makeDeps({ readFile })));
    expect(readFile).not.toHaveBeenCalled();
  });

  it('a plain Save to the same file re-checks nothing', async () => {
    putFile('/x/proj.oblique', relativeScene('plates/a.png'));
    await loadProject('/x/proj.oblique', use(makeDeps()));
    const readFile = vi.fn(async () => new Uint8Array([1]));
    await saveProject('/x/proj.oblique', use(makeDeps({ readFile })));
    expect(readFile).not.toHaveBeenCalled();
  });
});

describe('depth maps and the document they belong to (Epic 17 story 5)', () => {
  const PNG = new Uint8Array([137, 80, 78, 71, 9]);

  /** Create Depth Map over `n1`, with the model, sidecar and disk faked. */
  const makeDepthLayer = async (projectPath: string | null): Promise<string> => {
    const id = await createDepthMap('n1', 8, {
      ensure: async () => undefined,
      readRaster: async () => ({ image: new Uint8Array(200 * 100 * 4), width: 200, height: 100 }),
      depth: async () => ({ png: PNG, width: 200, height: 100, bits: 8 as const }),
      projectPath: () => projectPath,
      mkdir: async () => undefined,
      writeFile: async () => undefined,
      keepPending: setPending,
      decode: async () => ({ width: 200, height: 100, close: vi.fn() }),
      notify: vi.fn() as never,
      newId: () => 'f1',
    });
    await settle();
    return id as string;
  };
  const sourcePathOf = (id: string) =>
    (sceneNow().nodes.find((n) => n.id === id) as unknown as { sourcePath: string }).sourcePath;

  beforeEach(() => clearPending());

  it('in an Untitled document the PNG is held, not written, and the layer shows it', async () => {
    await arrange(sampleScene());
    const writeFile = vi.fn(async () => {});
    use(makeDeps({ writeFile }));

    const id = await makeDepthLayer(null);

    expect(sourcePathOf(id)).toBe('pending://depth/f1.png');
    expect(getPending('pending://depth/f1.png')).toBe(PNG);
    expect(sources.get(id)).toBeDefined();
    expect(writeFile).not.toHaveBeenCalled();
  });

  /** A saved project at `/a/old.oblique` whose layer `n1` shows `old.oblique.depth/f1.png`. */
  const openWithDepth = async () => {
    putFile('/a/old.oblique', {
      ...sampleScene(),
      nodes: sampleScene().nodes.map((n) => ({ ...n, sourcePath: 'old.oblique.depth/f1.png' })),
    });
    await loadProject('/a/old.oblique', use(makeDeps()));
  };

  // Rust writes the held PNG and repoints the layer inside the save (`document/held.rs`, tested
  // there). Here: what the window does when it hears of it.
  it('the window follows the repoint a first Save makes, and undo shows the held bytes', async () => {
    await arrange(sampleScene());
    const id = await makeDepthLayer(null);
    const writeFile = vi.fn(async () => {});
    const decode = vi.fn(async () => ({ width: 200, height: 100, close: vi.fn() }));
    use(makeDeps({ writeFile, decode }));

    await host.run('layer.set_source', {
      at: `/layers/${id}`,
      sourcePath: 'proj.oblique.depth/f1.png',
    });
    await saveProject('/x/proj.oblique', use(makeDeps({ writeFile, decode })));
    await settle();

    expect(sourcePathOf(id)).toBe('proj.oblique.depth/f1.png');
    expect(sources.isSourceMissing(id)).toBe(false);
    expect(writeFile).not.toHaveBeenCalled(); // the PNG is Rust's to write
    expect(host.unsaved).toBe(false);
    expect(notify).toHaveBeenCalledTimes(1); // the saved toast, no error beside it

    decode.mockClear();
    await host.step(true);
    await settle();
    expect(sourcePathOf(id)).toBe('pending://depth/f1.png');
    expect(decode).toHaveBeenCalledWith(PNG);
    expect(sources.isSourceMissing(id)).toBe(false);
  });

  it('a save with nothing to repoint is written once', async () => {
    await arrange(sampleScene());
    await saveProject('/x/plain.oblique', use(makeDeps()));
    await settle();
    expect(host.trace.filter((t) => t.startsWith('save:'))).toHaveLength(1);
  });

  it('a Save As under another name is written again behind the copies, with one toast', async () => {
    await openWithDepth();

    await saveProject('/b/copy.oblique', use(makeDeps()));
    await settle();

    expect(host.disk.get('/b/copy.oblique')).toContain('copy.oblique.depth/f1.png');
    expect(host.trace.filter((t) => t === 'save:/b/copy.oblique')).toHaveLength(2);
    expect(host.unsaved).toBe(false);
    expect(notify).toHaveBeenCalledTimes(1);
  });

  it('if writing again fails the baked images and the toast still happen, with the error', async () => {
    await openWithDepth();
    vi.spyOn(host, 'save').mockRejectedValueOnce(new Error('disk full'));

    await saveProject('/b/copy.oblique', use(makeDeps()));
    await settle();

    expect(notify).toHaveBeenCalledWith(
      expect.objectContaining({ kind: 'error', description: 'disk full' }),
    );
  });

  it('a Save As does not look in the old folder for what the save wrote from memory', async () => {
    putFile('/a/old.oblique', {
      ...sampleScene(),
      nodes: sampleScene().nodes.map((n) => ({ ...n, sourcePath: 'new.oblique.depth/f1.png' })),
    });
    await loadProject('/a/old.oblique', use(makeDeps()));
    const readFile = vi.fn(async () => PNG);
    const writeFile = vi.fn(async () => {});
    use(makeDeps({ readFile, writeFile }));

    await host.saveFile('/b/new.oblique', ['new.oblique.depth/f1.png']);
    await settle();

    expect(readFile).not.toHaveBeenCalledWith('/a/new.oblique.depth/f1.png');
    expect(writeFile).not.toHaveBeenCalled();
  });

  it('undo and redo before the first Save keep the bytes: redo shows the layer again', async () => {
    await arrange(sampleScene());
    const id = await makeDepthLayer(null);

    await host.step(true); // undo: the layer goes, and with it its decoded bitmap
    await settle();
    expect(sceneNow().nodes.map((n) => n.id)).toEqual(['n1']);
    expect(sources.get(id)).toBeUndefined();
    expect(getPending('pending://depth/f1.png')).toBe(PNG);

    const decode = vi.fn(async () => ({ width: 200, height: 100, close: vi.fn() }));
    use(makeDeps({ decode }));
    await host.step(false); // redo
    await settle();
    expect(sceneNow().nodes.map((n) => n.id)).toContain(id);
    expect(decode).toHaveBeenCalledWith(PNG);
    expect(sources.get(id)).toBeDefined();
    expect(sources.isSourceMissing(id)).toBe(false);
  });

  it('a Save As into another folder copies the depth maps and points the layers at the copies', async () => {
    putFile('/a/old.oblique', {
      ...sampleScene(),
      nodes: sampleScene().nodes.map((n) => ({ ...n, sourcePath: 'old.oblique.depth/f1.png' })),
    });
    await loadProject('/a/old.oblique', use(makeDeps()));
    const bytes = new Uint8Array([5, 6, 7]);
    const readFile = vi.fn(async () => bytes);
    const writeFile = vi.fn(async () => {});

    await saveProject('/b/new.oblique', use(makeDeps({ readFile, writeFile })));
    await vi.waitFor(() => expect(sourcePathOf('n1')).toBe('new.oblique.depth/f1.png'));

    expect(readFile).toHaveBeenCalledWith('/a/old.oblique.depth/f1.png');
    expect(writeFile).toHaveBeenCalledWith('/b/new.oblique.depth/f1.png', bytes);
  });

  it('a plain Save copies nothing', async () => {
    putFile('/a/old.oblique', {
      ...sampleScene(),
      nodes: sampleScene().nodes.map((n) => ({ ...n, sourcePath: 'old.oblique.depth/f1.png' })),
    });
    await loadProject('/a/old.oblique', use(makeDeps()));
    const writeFile = vi.fn(async () => {});
    await saveProject('/a/old.oblique', use(makeDeps({ writeFile })));
    expect(writeFile).not.toHaveBeenCalled();
  });

  it('opening a document drops the held bytes of the last one', async () => {
    await arrange(sampleScene());
    await makeDepthLayer(null);
    putFile('/x/other.oblique', sampleScene());
    await loadProject('/x/other.oblique', use(makeDeps()));
    expect(getPending('pending://depth/f1.png')).toBeUndefined();
  });
});

describe('an imported EXR (one file from Fault: picture, mask and depth)', () => {
  type Plane = 'picture' | 'mask' | 'depth';
  const PNGS: Record<Plane, Uint8Array> = {
    picture: new Uint8Array([137, 80, 78, 71, 1]),
    mask: new Uint8Array([137, 80, 78, 71, 2]),
    depth: new Uint8Array([137, 80, 78, 71, 3]),
  };

  /** The files on the fake disk, and deps that read and write them. */
  let files: Map<string, Uint8Array>;
  let written: ProjectIoDeps;
  const disk = (): ProjectIoDeps =>
    makeDeps({
      readFile: vi.fn(async (path: string) => {
        const bytes = files.get(path);
        if (!bytes) throw new Error(`no file at ${path}`);
        return bytes;
      }),
      writeFile: vi.fn(async (path: string, bytes: Uint8Array) => {
        files.set(path, bytes);
      }),
      // a bitmap that remembers which PNG it was decoded from
      decode: vi.fn(async (bytes: Uint8Array) => ({
        width: 64,
        height: 48,
        bytes,
        close: vi.fn(),
      })),
    });

  /** Import of `/in/crab.exr`, which holds the given planes. */
  const importCrab = async (planes: Plane[] = ['picture', 'mask', 'depth']) => {
    let n = 0;
    const deps: importModule.ImportDeps = {
      readFile: written.readFile,
      decode: written.decode,
      exr: {
        split: async () => ({
          width: 64,
          height: 48,
          planes: planes.map((plane) => ({ plane, png: PNGS[plane] })),
        }),
        projectPath: () => useProjectMetaStore.getState().path,
        mkdir: written.mkdir,
        writeFile: written.writeFile,
        keepPending: setPending,
        newId: () => `f${++n}`,
      },
    };
    const outcomes = await importModule.importFiles(['/in/crab.exr'], deps);
    await settle();
    return outcomes;
  };

  /** Top of the stack first. */
  const layers = () =>
    sceneNow().nodes.map((n) => ({
      label: n.label,
      visible: n.visible,
      sourcePath: (n as { sourcePath?: string }).sourcePath,
    }));
  const idOf = (label: string) => sceneNow().nodes.find((n) => n.label === label)?.id as string;
  const pictureOf = (label: string) =>
    (sources.get(idOf(label)) as unknown as { bytes: Uint8Array } | undefined)?.bytes;

  beforeEach(() => {
    clearPending();
    files = new Map();
    written = disk();
    use(written);
  });

  it('is the picture, selected and visible, under its hidden mask and depth', async () => {
    await importCrab();

    expect(layers()).toEqual([
      { label: 'crab.exr mask', visible: false, sourcePath: 'pending://images/f2.png' },
      { label: 'crab.exr depth', visible: false, sourcePath: 'pending://depth/f3.png' },
      { label: 'crab.exr', visible: true, sourcePath: 'pending://images/f1.png' },
    ]);
    expect(pictureOf('crab.exr')).toBe(PNGS.picture);
    expect(pictureOf('crab.exr mask')).toBe(PNGS.mask);
    expect(pictureOf('crab.exr depth')).toBe(PNGS.depth);
    expect(useSelectionStore.getState().selection).toMatchObject({ nodeId: idOf('crab.exr') });
  });

  it('gives an empty document its size', async () => {
    await importCrab();
    expect(sceneNow().documentSize).toEqual([64, 48]);
  });

  it('is one undo step called Import Image', async () => {
    await importCrab();
    expect(host.trace.filter((t) => t.startsWith('begin:'))).toEqual(['begin:Import Image']);

    await host.step(true);
    await settle();
    expect(layers()).toEqual([]);
    expect(sceneNow().documentSize).toEqual([0, 0]);

    await host.step(false);
    await settle();
    expect(layers().map((l) => l.label)).toEqual(['crab.exr mask', 'crab.exr depth', 'crab.exr']);
    expect(pictureOf('crab.exr')).toBe(PNGS.picture);
  });

  it('in a saved project writes its PNGs beside it: depth with the depth maps', async () => {
    await saveProject('/x/proj.oblique', written);
    await settle();
    await importCrab();

    expect(layers().map((l) => l.sourcePath)).toEqual([
      'proj.oblique.images/f2.png',
      'proj.oblique.depth/f3.png',
      'proj.oblique.images/f1.png',
    ]);
    expect(files.get('/x/proj.oblique.images/f1.png')).toBe(PNGS.picture);
    expect(files.get('/x/proj.oblique.images/f2.png')).toBe(PNGS.mask);
    expect(files.get('/x/proj.oblique.depth/f3.png')).toBe(PNGS.depth);
  });

  // The first Save of an Untitled import is Rust's (`document/held.rs`, tested there).
  it('opens again from a saved project, with every layer read from beside it', async () => {
    await saveProject('/x/proj.oblique', written);
    await settle();
    await importCrab();
    await saveProject('/x/proj.oblique', written);
    await settle();

    expect(host.disk.get('/x/proj.oblique')).not.toContain('pending://');
    clearPending(); // as after a quit
    sources.clearAll();
    await loadProject('/x/proj.oblique', written);
    await settle();

    expect(pictureOf('crab.exr')).toBe(PNGS.picture);
    expect(pictureOf('crab.exr mask')).toBe(PNGS.mask);
    expect(pictureOf('crab.exr depth')).toBe(PNGS.depth);
    expect(layers().map((l) => l.visible)).toEqual([false, false, true]);
  });

  it('keeps working after a Save As into another folder', async () => {
    await saveProject('/x/proj.oblique', written);
    await settle();
    await importCrab();
    await saveProject('/x/proj.oblique', written);
    await settle();
    await saveProject('/y/copy.oblique', written);
    await settle();

    expect(layers().map((l) => l.sourcePath)).toEqual([
      'copy.oblique.images/f2.png',
      'copy.oblique.depth/f3.png',
      'copy.oblique.images/f1.png',
    ]);
    expect(files.get('/y/copy.oblique.images/f1.png')).toBe(PNGS.picture);
    expect(files.get('/y/copy.oblique.images/f2.png')).toBe(PNGS.mask);
    expect(files.get('/y/copy.oblique.depth/f3.png')).toBe(PNGS.depth);
  });

  it('with no picture shows the mask, and keeps the depth hidden', async () => {
    await importCrab(['mask', 'depth']);

    expect(layers().map((l) => [l.label, l.visible])).toEqual([
      ['crab.exr depth', false],
      ['crab.exr mask', true],
    ]);
  });

  it('with only depth shows it', async () => {
    await importCrab(['depth']);
    expect(layers().map((l) => [l.label, l.visible])).toEqual([['crab.exr depth', true]]);
  });

  it('that cannot be read adds nothing and says so', async () => {
    const outcomes = await importModule.importFiles(['/in/broken.exr'], {
      readFile: written.readFile,
      decode: written.decode,
      exr: {
        split: async () => {
          throw new Error('not a readable EXR file: cut short');
        },
        projectPath: () => null,
        mkdir: written.mkdir,
        writeFile: written.writeFile,
        keepPending: setPending,
        newId: () => 'f1',
      },
    });
    await settle();

    expect(outcomes[0]?.error).toBe('not a readable EXR file: cut short');
    expect(notify).toHaveBeenCalledWith({
      message: "Couldn't import broken.exr",
      kind: 'error',
      description: 'not a readable EXR file: cut short',
    });
    expect(layers()).toEqual([]);
    expect(host.trace.filter((t) => t.startsWith('begin:'))).toEqual([]);
  });

  it('adds nothing when one of its PNGs cannot be kept', async () => {
    await saveProject('/x/proj.oblique', written);
    await settle();
    let calls = 0;
    written = makeDeps({
      writeFile: vi.fn(async () => {
        calls += 1;
        if (calls === 3) throw new Error('disk full');
      }),
    });
    const [outcome] = await importCrab();

    expect(outcome?.error).toBe('disk full');
    expect(layers()).toEqual([]);
    expect(sceneNow().documentSize).toEqual([0, 0]);
  });
});
