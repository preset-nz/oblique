# Pinned baseline: the TypeScript cook's dumps

**Pinned: the Rust code is held to these. Never regenerate. Change a Rust limit only on design merit.**

These are `crates/oblique-raster/tests/parity/<name>/` (every call the webview cook made of the four rasterisers: vector layers, text, vector and pixel masks), held by `tests/parity.rs`.

- **Producer:** commit `6c2e2ad` (`refactor(app): keep the geometry the compositor module held`), the last commit before `src/cook/` and `src/compositor/` were deleted (Epic 29 story 6). They were made by the rasteriser calls of the webview cook (`src/cook/cook.ts`, with `src/scene/vectorRasterize.ts`, `maskRasterize.ts` and `textRasterize.ts`), packed by `renderDump.ts`.
- **Read the old producer:** `git show 6c2e2ad:src/cook/cook.ts`, `git show 6c2e2ad:src/compositor/composite.ts`, `git show 6c2e2ad:src/dev/renderDump.ts`.
- **The dumps were made over several days** (2026-12-01 to 2026-12-11, `git log -- crates/oblique-raster/tests/parity`). `6c2e2ad` is the producer's final state, not necessarily the exact commit each file was dumped at.
- **`BASELINE.sha256` gates it.** It lists the SHA-256 of every file under this folder except `BASELINE.md` and itself, and `tests/baseline.rs` fails when a file is changed, missing or unlisted. A dump is never deleted or rewritten; the way to change one is a decision to re-pin, made by Georg, made again from the Rust cook.
- **The input documents** (`tests/docs/raster-parity.oblique` and the window fixtures) stay with these. A changed input would no longer match its baseline, so an input document changes only together with a decision to re-pin.
- **The sheets** (`just render-parity`, `raster-parity`, `cook-parity`, `export-parity`, `image-parity`) read these files. "The pinned TypeScript" in them means this folder.
