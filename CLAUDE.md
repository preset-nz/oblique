# Oblique — Claude instructions

Local-first image editor built around a modifier stack. Tauri 2 + React 19 + TypeScript + Tailwind v4 + @preset.nz/ux-kit (Base UI, Phosphor) + Zustand. Python sidecar (uv, NumPy + Pillow) for the pixel maths of ops. Rust (`crates/`) owns the document, image decode (`oblique-image`), vector and text raster, the headless cook and `oblique render`, and the `wgpu` compositor that is replacing Canvas 2D (Epic 29). A question about how pixels get made is answered from `architecture.md`, not from the summary here.

## Where the truth lives

- **Design & plans:** `~/rhizomatic-preset/guidance/projects/oblique/` — NOT in this repo.
  - `design/architecture.md` — which language owns what, the crates table and the locked decisions (compositor, sidecar frame protocol, backend-tagged ops, dirty rules, no DB). Read it, and the decisions in the project README, before answering a design question ("what if Oblique could…") or implementing anything; follow them, and raise one that looks wrong rather than working around it (leans, not law: `~/.claude/CLAUDE.md`).
  - `features/NN-*/` — epics and feature stories. Work is story-driven: implement exactly one story's scope against its acceptance criteria.

## Workflow

Family rules (one story per commit, `just check`, subagents don't commit) are in `../../CLAUDE.md`.

- Story docs' "Components touched" file paths are contractual.
- A change Georg hasn't seen in the window gets a fixture: `just fixtures <name>` writes `tests/window/fixtures/<name>.oblique` with the steps to check in its Notes. Georg opens it with `just window-check <name>` (a fresh copy on his Desktop); give him that command.
- `just smoke` runs the window tests in `tests/window/*.toml` (`app-smoke`, docs in `~/rhizomatic-preset/guidance/projects/app-smoke/README.md`) against a debug bundle in `target/smoke`, driving the menu bar with the app in the background, on copies of the fixtures. It needs `app-smoke` installed and a logged-in session, so it isn't part of `just check`, and **Oblique must be closed** (the app and `just run`): it refuses to start beside one. It keeps and restores the app's recent documents, window state and panel state around the run. Dialogs (Open, Save As, Export, the close guard) and anything inside the page are beyond it; those stay for a person.
- `just run` (`pnpm tauri dev`): Vite HMR reloads the webview only, and the Python sidecar is spawned once at app start. Restart `just run` after Python sidecar changes; `src-tauri` changes are rebuilt by tauri dev.

## Hard rules

- Op parameter metadata lives in the op's home backend (Python or Rust) — TypeScript never hardcodes param schemas; the UI is generated from `list_ops`.
- Ops are pure and deterministic, RGBA8 same-size in/out, input never mutated.
- The scene object stays JSON-serialisable — no ImageBitmap or handles in the Zustand scene; caches live in the separate cache map.
- All overlay/geometry coordinates are document space; screen space exists only at pointer-event and paint edges via the shared `viewTransform`.
- Pointer Events API only — no mouse/touch handlers anywhere.

## Naming

The product name may still change. In `tauri.conf.json` it is `productName`, the window title, and the `.oblique` document type name in `fileAssociations`.
