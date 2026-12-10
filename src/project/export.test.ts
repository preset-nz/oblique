import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Composite2DContext } from '@/compositor/composite';
import type { PixelNode, Scene, SceneNode } from '@/scene/types';

vi.mock('@preset.nz/ux-kit', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@preset.nz/ux-kit')>()),
  notify: vi.fn(() => 'toast-id'),
  dismissNotification: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-dialog', () => ({
  save: vi.fn(),
  open: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-fs', () => ({
  writeFile: vi.fn(),
  readFile: vi.fn(),
  readTextFile: vi.fn(),
  writeTextFile: vi.fn(),
  rename: vi.fn(),
}));

import { dismissNotification, notify } from '@preset.nz/ux-kit';
import type { ExportCanvas, ExportDeps, NativeExportDeps } from './export';
import {
  exportableNodes,
  exportPng,
  exportProof,
  renderFullRes,
  suggestedExportName,
} from './export';

function fakeBitmap(): ImageBitmap {
  return { close: vi.fn() } as unknown as ImageBitmap;
}

function pixelNode(id: string, overrides: Partial<PixelNode> = {}): PixelNode {
  return {
    id,
    label: id,
    type: 'pixel',
    state: 'active',
    output: 'image',
    cameraId: null,
    modifiers: [],
    visible: true,
    blendMode: 'normal',
    opacity: 1,
    dirty: { draft: false, working: false },
    sourcePath: `/pics/${id}.png`,
    sourceSize: [200, 100],
    ...overrides,
  };
}

function makeScene(nodes: SceneNode[], documentSize: [number, number] = [200, 100]): Scene {
  return {
    id: 'scene-1',
    nodes,
    cameras: [],
    defaultCameraId: null,
    resolution: 'working',
    documentSize,
  };
}

/** Records every drawImage call so tests can assert the composite actually ran. */
function fakeCtx(): Composite2DContext & {
  drawCalls: number;
  translateCalls: [number, number][];
} {
  const translateCalls: [number, number][] = [];
  const ctx = {
    drawCalls: 0,
    translateCalls,
    globalAlpha: 1,
    globalCompositeOperation: 'source-over' as GlobalCompositeOperation,
    imageSmoothingEnabled: false,
    drawImage: vi.fn(() => {
      ctx.drawCalls++;
    }),
    save: vi.fn(),
    restore: vi.fn(),
    translate: vi.fn((x: number, y: number) => {
      translateCalls.push([x, y]);
    }),
    rotate: vi.fn(),
    scale: vi.fn(),
    beginPath: vi.fn(),
    rect: vi.fn(),
    clip: vi.fn(),
    fillStyle: '',
    fillRect: vi.fn(),
    strokeStyle: '',
    lineWidth: 0,
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    stroke: vi.fn(),
  };
  return ctx as unknown as Composite2DContext & {
    drawCalls: number;
    translateCalls: [number, number][];
  };
}

function makeDeps(
  scene: Scene,
  overrides: Partial<ExportDeps> = {},
): ExportDeps & { ctx: ReturnType<typeof fakeCtx> } {
  const ctx = fakeCtx();
  const canvas: ExportCanvas = {
    getContext: () => ctx,
    convertToBlob: vi.fn(async () => new Blob(['fake-png'])),
  };
  return {
    getScene: () => scene,
    cookFullRes: vi.fn(async () => ({ bitmap: fakeBitmap() })),
    getBaked: vi.fn(() => undefined),
    createCanvas: vi.fn(() => canvas),
    blobToBytes: vi.fn(async () => new Uint8Array([1, 2, 3])),
    pickSavePath: vi.fn(async () => '/out/export.png'),
    writeFile: vi.fn(async () => {}),
    ctx,
    ...overrides,
  };
}

describe('exportableNodes', () => {
  it('keeps visible nodes of both output types — masks must cook so the span walk can clip', () => {
    const nodes = [
      pixelNode('a', { visible: true, output: 'image' }),
      pixelNode('b', { visible: false, output: 'image' }),
      pixelNode('c', { visible: true, output: 'mask' }),
    ];
    expect(exportableNodes(makeScene(nodes)).map((n) => n.id)).toEqual(['a', 'c']);
  });
});

describe('suggestedExportName', () => {
  it('derives from the project path, stripping the .oblique extension', () => {
    expect(suggestedExportName('/Users/g/art/piece.oblique')).toBe('piece.png');
  });

  it('falls back to untitled.png with no project path', () => {
    expect(suggestedExportName(null)).toBe('untitled.png');
  });
});

describe('exportPng', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  /** The Rust side, as far as the webview can tell: events, then it settles. */
  function nativeDeps(
    scene: Scene,
    run: NativeExportDeps['run'] = vi.fn(async (_path, onEvent) => {
      onEvent({ event: 'progress', done: 0, total: 1, label: 'a' });
      onEvent({ event: 'done', width: 200, height: 100 });
    }),
  ): NativeExportDeps {
    return {
      getScene: () => scene,
      pickSavePath: vi.fn(async () => '/out/export.png'),
      run,
      cancel: vi.fn(async () => {}),
    };
  }

  it('asks Rust to export to the chosen file, and says so when it is written', async () => {
    const deps = nativeDeps(makeScene([pixelNode('a')]));

    await exportPng(deps);

    expect(deps.run).toHaveBeenCalledWith('/out/export.png', expect.any(Function));
    expect(notify).toHaveBeenCalledWith({
      message: 'Exported export.png',
      kind: 'success',
    });
  });

  it('shows a persistent snackbar with Cancel, moves it on each layer, and dismisses it before the result', async () => {
    const run: NativeExportDeps['run'] = vi.fn(async (_path, onEvent) => {
      onEvent({ event: 'progress', done: 0, total: 2, label: 'Sky' });
      onEvent({ event: 'progress', done: 1, total: 2, label: 'Text' });
      onEvent({ event: 'done', width: 200, height: 100 });
    });
    const deps = nativeDeps(makeScene([pixelNode('a'), pixelNode('b')]), run);

    await exportPng(deps);

    const messages = (notify as ReturnType<typeof vi.fn>).mock.calls.map(
      ([n]) => (n as { message: string }).message,
    );
    expect(messages).toEqual([
      'Exporting 0 / 2',
      'Exporting 1 / 2 — Sky',
      'Exporting 2 / 2 — Text',
      'Exported export.png',
    ]);
    expect(notify).toHaveBeenCalledWith(
      expect.objectContaining({
        persistent: true,
        action: expect.objectContaining({ label: 'Cancel' }),
      }),
    );
    expect(dismissNotification).toHaveBeenCalledWith('toast-id');
  });

  it("the snackbar's Cancel cancels the Rust export, and a cancelled export says so rather than succeeding", async () => {
    const run: NativeExportDeps['run'] = vi.fn(async (_path, onEvent) => {
      onEvent({ event: 'progress', done: 0, total: 1, label: 'a' });
      // the user presses Cancel on the toast that is showing
      const shown = (notify as ReturnType<typeof vi.fn>).mock.calls.at(-1)?.[0] as {
        action: { onClick: () => void };
      };
      shown.action.onClick();
      onEvent({ event: 'cancelled' });
    });
    const deps = nativeDeps(makeScene([pixelNode('a')]), run);

    await exportPng(deps);

    expect(deps.cancel).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenLastCalledWith({ message: 'Export cancelled' });
    expect(notify).not.toHaveBeenCalledWith(expect.objectContaining({ kind: 'success' }));
  });

  it("says what failed, in Rust's words, and not that it was exported", async () => {
    const run: NativeExportDeps['run'] = vi.fn(async () => {
      // `invoke` rejects with the bare string
      throw '"Sky": the sidecar went away';
    });
    const deps = nativeDeps(makeScene([pixelNode('a')]), run);

    await exportPng(deps);

    expect(notify).toHaveBeenLastCalledWith({
      message: 'Export failed',
      kind: 'error',
      description: '"Sky": the sidecar went away',
    });
    expect(dismissNotification).toHaveBeenCalled();
  });

  it('ignores a second export while one runs, and takes another once it has ended', async () => {
    let finish: () => void = () => {};
    const run: NativeExportDeps['run'] = vi.fn(
      (_path, onEvent) =>
        new Promise<void>((resolve) => {
          finish = () => {
            onEvent({ event: 'done', width: 1, height: 1 });
            resolve();
          };
        }),
    );
    const deps = nativeDeps(makeScene([pixelNode('a')]), run);

    const first = exportPng(deps);
    await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(1));
    await exportPng(deps);
    expect(run).toHaveBeenCalledTimes(1);

    finish();
    await first;
    const again = exportPng(deps);
    await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(2));
    finish();
    await again;
  });

  it('does nothing (no success snackbar) when the document has no size', async () => {
    const deps = nativeDeps(makeScene([], [0, 0]));

    await exportPng(deps);

    expect(deps.run).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledWith(
      expect.objectContaining({ message: 'Nothing to export', kind: 'error' }),
    );
  });

  it('exports nothing when the save dialog is cancelled (dialog comes first)', async () => {
    const deps = nativeDeps(makeScene([pixelNode('a')]));
    deps.pickSavePath = vi.fn(async () => null);

    await exportPng(deps);

    expect(deps.run).not.toHaveBeenCalled();
    expect(notify).not.toHaveBeenCalled();
  });
});

describe('exportProof', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  const proofOptions = {
    margin: 10 as number | null,
    paper: 'white' as const,
    marks: true,
    edgeMarks: false,
    bars: true,
    steps: 5 as const,
    barEdge: 'bottom' as const,
  };

  it('renders the same composite, then wraps it in a margin canvas and writes it', async () => {
    const work = fakeCtx();
    const sheet = Object.assign(fakeCtx(), { arc: vi.fn() });
    const workCanvas: ExportCanvas = {
      getContext: () => work,
      convertToBlob: vi.fn(async () => new Blob(['work'])),
    };
    const sheetCanvas: ExportCanvas = {
      getContext: () => sheet,
      convertToBlob: vi.fn(async () => new Blob(['sheet'])),
    };
    const createCanvas = vi.fn((w: number, h: number) =>
      w === 200 && h === 100 ? workCanvas : sheetCanvas,
    );
    const deps = makeDeps(makeScene([pixelNode('a')]), { createCanvas });

    await exportProof(proofOptions, deps);

    expect(createCanvas).toHaveBeenCalledWith(200, 100); // plain-export size
    expect(createCanvas).toHaveBeenCalledWith(220, 120); // + 2 × margin
    const proofDraws = (sheet.drawImage as ReturnType<typeof vi.fn>).mock.calls;
    expect(proofDraws).toEqual([[workCanvas, 10, 10]]); // once, native size, no size args
    expect(sheetCanvas.convertToBlob).toHaveBeenCalled();
    expect(workCanvas.convertToBlob).not.toHaveBeenCalled();
    expect(deps.writeFile).toHaveBeenCalledWith('/out/export.png', expect.any(Uint8Array));
    expect(notify).toHaveBeenCalledWith(expect.objectContaining({ kind: 'success' }));
  });

  it('defaults a null margin to 8% of the short edge', async () => {
    const deps = makeDeps(makeScene([pixelNode('a')], [200, 100]));
    await exportProof({ ...proofOptions, margin: null }, deps);
    expect(deps.createCanvas).toHaveBeenCalledWith(216, 116); // round(100 × 0.08) = 8
  });

  it('writes nothing when the save dialog is cancelled', async () => {
    const deps = makeDeps(makeScene([pixelNode('a')]), { pickSavePath: vi.fn(async () => null) });
    await exportProof(proofOptions, deps);
    expect(deps.cookFullRes).not.toHaveBeenCalled();
    expect(deps.writeFile).not.toHaveBeenCalled();
  });
});

describe("the proof's render draws each bitmap at the rect it was cooked over (layer-overflow.md)", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  const textNode = (id: string, overrides: Partial<SceneNode> = {}) =>
    ({
      ...pixelNode(id),
      type: 'text',
      sourcePath: undefined,
      sourceSize: undefined,
      ...overrides,
    }) as unknown as SceneNode;
  const noToast = { show: vi.fn(), dismiss: vi.fn() };

  it('an active text layer past the page: its one-shot cook rect, not the page', async () => {
    const bitmap = fakeBitmap();
    const rect = { x: -64, y: 0, w: 328, h: 100 };
    const deps = makeDeps(makeScene([textNode('t')]), {
      cookFullRes: vi.fn(async () => ({ bitmap, rect })),
    });

    await renderFullRes(deps, undefined, { current: false }, noToast);

    expect(deps.ctx.drawImage).toHaveBeenCalledWith(bitmap, -64, 0, 328, 100);
  });

  it('a locked text layer: the bake with the rect it was baked over', async () => {
    const bitmap = fakeBitmap();
    const rect = { x: 0, y: -128, w: 200, h: 228 };
    const deps = makeDeps(makeScene([textNode('t', { state: 'locked' })]), {
      getBaked: vi.fn(() => ({ bitmap, rect })),
    });

    await renderFullRes(deps, undefined, { current: false }, noToast);

    expect(deps.cookFullRes).not.toHaveBeenCalled();
    expect(deps.ctx.drawImage).toHaveBeenCalledWith(bitmap, 0, -128, 200, 228);
  });
});
