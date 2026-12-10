import { beforeEach, describe, expect, it, vi } from 'vitest';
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
import type { NativeExportDeps } from './export';
import { exportPng, exportProof, suggestedExportName, suggestedProofName } from './export';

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
    run: NativeExportDeps['run'] = vi.fn(async (_request, onEvent) => {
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

    expect(deps.run).toHaveBeenCalledWith(
      { kind: 'png', path: '/out/export.png' },
      expect.any(Function),
    );
    expect(notify).toHaveBeenCalledWith({
      message: 'Exported export.png',
      kind: 'success',
    });
  });

  it('shows a persistent snackbar with Cancel, moves it on each layer, and dismisses it before the result', async () => {
    const run: NativeExportDeps['run'] = vi.fn(async (_request, onEvent) => {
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
    const run: NativeExportDeps['run'] = vi.fn(async (_request, onEvent) => {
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
    margin: null as number | null,
    paper: 'white' as const,
    marks: true,
    edgeMarks: false,
    bars: true,
    steps: 5 as const,
    barEdge: 'bottom' as const,
  };

  function nativeDeps(scene: Scene, run?: NativeExportDeps['run']): NativeExportDeps {
    return {
      getScene: () => scene,
      pickSavePath: vi.fn(async () => '/out/export-proof.png'),
      run:
        run ??
        vi.fn(async (_request, onEvent) => {
          onEvent({ event: 'progress', done: 0, total: 1, label: 'a' });
          onEvent({ event: 'done', width: 216, height: 116 });
        }),
      cancel: vi.fn(async () => {}),
    };
  }

  it('asks Rust for a proof with the dialog options as they are, and says so when it is written', async () => {
    const deps = nativeDeps(makeScene([pixelNode('a')]));

    await exportProof(proofOptions, deps);

    // `margin: null` goes to Rust as it is: the default margin is resolved there, from the size
    // the cook really makes
    expect(deps.run).toHaveBeenCalledWith(
      { kind: 'proof', path: '/out/export-proof.png', proof: proofOptions },
      expect.any(Function),
    );
    expect(notify).toHaveBeenCalledWith({ message: 'Exported export-proof.png', kind: 'success' });
  });

  it('sends a typed margin as typed', async () => {
    const deps = nativeDeps(makeScene([pixelNode('a')]));
    await exportProof({ ...proofOptions, margin: 24 }, deps);
    expect(deps.run).toHaveBeenCalledWith(
      expect.objectContaining({ proof: expect.objectContaining({ margin: 24 }) }),
      expect.any(Function),
    );
  });

  it('suggests <name>-proof.png', () => {
    expect(suggestedProofName('/p/Beach day.oblique')).toBe('Beach day-proof.png');
    expect(suggestedProofName(null)).toBe('untitled-proof.png');
  });

  it("says what failed, in Rust's words, e.g. when the work area would be overlapped", async () => {
    const run: NativeExportDeps['run'] = vi.fn(async () => {
      throw new Error('the marks need a margin of at least 30 px');
    });
    await exportProof(proofOptions, nativeDeps(makeScene([pixelNode('a')]), run));
    expect(notify).toHaveBeenCalledWith({
      message: 'Export failed',
      kind: 'error',
      description: 'the marks need a margin of at least 30 px',
    });
    expect(notify).not.toHaveBeenCalledWith(expect.objectContaining({ kind: 'success' }));
  });

  it('exports nothing when the save dialog is cancelled', async () => {
    const deps = nativeDeps(makeScene([pixelNode('a')]));
    deps.pickSavePath = vi.fn(async () => null);
    await exportProof(proofOptions, deps);
    expect(deps.run).not.toHaveBeenCalled();
  });
});
