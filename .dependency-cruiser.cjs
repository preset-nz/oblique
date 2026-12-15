/**
 * Layer-boundary enforcement — see design/architecture.md §Layer boundaries
 * in the guidance repo (source of truth; transcribed here, not invented).
 * Wired into `just check` as a build-failing gate.
 */
module.exports = {
  forbidden: [
    {
      name: 'no-circular',
      severity: 'error',
      comment: 'Circular imports make the dependency graph impossible to reason about.',
      from: {},
      to: { circular: true },
    },
    {
      name: 'no-orphans',
      severity: 'warn',
      comment:
        'Modules nothing imports yet — expected noise early in a layer\'s life (e.g. src/scene ' +
        'before anything consumes it); warn, not error.',
      from: { orphan: true, pathNot: ['\\.(test|spec)\\.[jt]sx?$', '\\.d\\.ts$'] },
      to: {},
    },
    {
      name: 'scene-is-the-bottom',
      severity: 'error',
      comment:
        'src/scene/ is the model — it must not know about rendering, cooking, panels, the ' +
        'sidecar, or app wiring.',
      from: { path: '^src/scene/' },
      to: { path: '^src/(canvas|compositor|cook|panels|sidecar|app)/' },
    },
    {
      name: 'engine-does-not-know-ui',
      severity: 'error',
      comment:
        'src/compositor/ and src/cook/ are engine layers; they never import UI. ' +
        '2026-12-16, Epic 29 story 5b: the one exception is `app/lastCook.ts`, the status ' +
        "bar's cook readout, which moved there from `cook/` because Rust's cook now fills it " +
        "and the webview cook (`cook/cook.ts`, kept only for the dev dumps) still publishes to it. " +
        'Story 6 deletes `src/cook/` and this exception with it.',
      from: { path: '^src/(compositor|cook)/' },
      to: { path: '^src/(panels|app)/', pathNot: '^src/app/lastCook\\.ts$' },
    },
    {
      name: 'panels-canvas-meet-via-stores',
      severity: 'error',
      comment: 'src/panels/ and src/canvas/ never import each other directly.',
      from: { path: '^src/panels/' },
      to: { path: '^src/canvas/' },
    },
    {
      name: 'canvas-panels-meet-via-stores',
      severity: 'error',
      comment: 'src/panels/ and src/canvas/ never import each other directly.',
      from: { path: '^src/canvas/' },
      to: { path: '^src/panels/' },
    },
    {
      name: 'tauri-frame-ipc-only-via-sidecar-transport',
      severity: 'error',
      comment:
        'Nobody outside src/sidecar/tauriTransport.ts touches Tauri IPC for the sidecar frame ' +
        'protocol (as built, client.ts is transport-injected for testability). Scoped to the ' +
        'two @tauri-apps/api submodules the frame transport actually uses (core: invoke, ' +
        'event: listen) — narrowed 2026-07-04 (pixel-node-import story) so other Tauri API ' +
        'surfaces (e.g. @tauri-apps/api/webview for drag-drop) remain usable elsewhere; the ' +
        'architecture note this gate encodes is specifically "Tauri IPC for frames". ' +
        '2026-10-01, Epic 20: `fonts/fontsIpc.ts` is the one other sanctioned `invoke` caller ' +
        '(font catalogue + outlines); it is not frame IPC. ' +
        '2026-10-07, Epic 21: `rhizome/transport.ts` is the third (the document host: ' +
        'pom_* commands and the commit/status events); it is not frame IPC either. ' +
        '2026-10-21, Epic 17 story 2c: `ai/sidecarSegment.ts` is the fourth (one `invoke` of ' +
        'app-kit\'s `app_kit_models_path`, for the model folder it hands the sidecar); not frame IPC. ' +
        '2026-11-29, Epic 29 story 2: `dev/renderDump.ts` is the fifth (the dev-only parity dump); ' +
        'not frame IPC, and never in a release build. ' +
        '2026-12-11, Epic 29 story 7: `project/exportIpc.ts` is the sixth (`export_run` and ' +
        '`export_cancel`, the export that runs in Rust); not frame IPC. ' +
        '2026-12-16, Epic 29 story 5b: `app/cookFeed.ts` is the seventh (`cook_subscribe`, ' +
        '`cook_pending_put` and `cook_layer_full`, the cook that runs in Rust); not sidecar frame ' +
        'IPC, though its messages share the frame format.',
      from: {
        pathNot: '^src/(sidecar/tauriTransport|fonts/fontsIpc|rhizome/transport|ai/sidecarSegment|dev/renderDump|project/exportIpc|app/cookFeed)\\.ts$',
      },
      to: { path: 'node_modules/@tauri-apps/api/(core|event)' },
    },
    {
      name: 'ui-stays-dumb',
      severity: 'error',
      comment:
        'src/components/ui/ (generated shadcn) imports nothing from the model/engine/sidecar ' +
        'layers — it stays presentational.',
      from: { path: '^src/components/ui/' },
      to: { path: '^src/(scene|cook|compositor|sidecar)/' },
    },
  ],
  options: {
    // A package taken by path (`link:../../packages/…`) resolves outside node_modules; it is
    // checked in its own repo, not cruised here.
    doNotFollow: { path: ['node_modules', '^\\.\\./\\.\\./packages/'] },
    // typescript 7 is outside dependency-cruiser's supported range, so it parses with swc
    // (a cruise with the tsc parser silently sees 0 modules).
    parser: 'swc',
    tsPreCompilationDeps: true,
    tsConfig: { fileName: 'tsconfig.json' },
    enhancedResolveOptions: {
      exportsFields: ['exports'],
      conditionNames: ['import', 'require', 'node', 'default'],
    },
  },
};
