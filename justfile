# Oblique — local-first image editor built around a modifier stack.
# Standard verbs: prep, install, run, check, build.

# Only the Windows `build` uses it: the build PC has no bash (guidance runbook windows-builds.md).
set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]

default:
    @just --list

[group('setup')]
prep:
    @echo "node:  $(node --version 2>/dev/null || echo MISSING)"
    @echo "pnpm:  $(pnpm --version 2>/dev/null || echo MISSING)"
    @echo "rustc: $(rustc --version 2>/dev/null || echo MISSING) (also builds sidecar/kernels, see just kernels)"
    @echo "uv:    $(uv --version 2>/dev/null || echo MISSING)"

[group('setup')]
install:
    pnpm install
    uv sync --project sidecar
    pnpm exec lefthook install

# Force-rebuild the native kernels crate (sidecar/kernels) — normally `uv
# sync` above only rebuilds it when the Rust sources changed.
[group('build')]
kernels:
    uv sync --project sidecar --reinstall-package oblique-kernels

# Run the app in its Tauri window. There is no browser-only mode (family rule, 2026-10-08).
[group('dev')]
run:
    pnpm tauri dev

# Node pages (docs/nodes/) from the words the kinds carry; the op kinds are read from
# the sidecar through uv. Rewrites each page's generated block and leaves the prose
# around it. The generator is its own crate (docs/gen) and the only thing that needs
# preset-docs, from crates.io (family-alignment: "preset-docs comes from crates.io").
[group('docs')]
docs:
    cargo run -q --manifest-path docs/gen/Cargo.toml

# Fails if a page is missing, stale or orphaned, or a kind has no summary.
[group('docs')]
docs-check:
    cargo run -q --manifest-path docs/gen/Cargo.toml -- --check

# Example images for the op pages (docs/nodes/img/) from the sample render: a
# colour strip, a cut-out by MobileSAM, then each op at its defaults and with
# one recipe, and a thumbnail for the index. Rewrites each page's Examples block,
# then the index. `just examples solid` makes only the named ops' pages and leaves the rest.
[group('docs')]
examples *ops:
    cd sidecar && uv run python ../scripts/node_examples.py {{ops}}
    just docs

[group('quality')]
check:
    just leaks
    ./node_modules/.bin/tsc --noEmit
    ./node_modules/.bin/biome check .
    uv run --project sidecar ruff check .
    uv run --project sidecar ruff format --check .
    uv run --project sidecar pytest sidecar
    ./node_modules/.bin/vitest run
    # tauri-build wants bundle.resources to exist; on a clean clone (CI) the PyInstaller
    # output isn't there, and checking doesn't need it. An existing build is left alone.
    mkdir -p sidecar/dist/oblique-sidecar
    cargo test --workspace --lib
    # The render crate's tests that need a window's worth of nothing but a GPU: parity with the pinned
    # TypeScript compositor on the dumps in crates/oblique-render/tests/parity/, and tiny documents with known
    # answers. With no adapter (CI on Ubuntu) they skip and print why; on a developer's Mac
    # OBLIQUE_REQUIRE_GPU=1 makes a missing GPU a failure, so they never skip silently there.
    OBLIQUE_REQUIRE_GPU="${OBLIQUE_REQUIRE_GPU:-$([ -z "${CI:-}" ] && echo 1)}" cargo test -p oblique-render --tests -- --nocapture
    # The raster crate's tests need no GPU, so they run everywhere, CI included: the pure maths against
    # the TypeScript's cases, the fills on tiny shapes, and parity with the pinned TypeScript's Canvas 2D rasterisers
    # on the dumps in crates/oblique-raster/tests/parity/.
    cargo test -p oblique-raster --tests -- --nocapture
    # The image crate's tests need no GPU either: decode and resize against the dumps in
    # crates/oblique-image/tests/parity/, and tiny pictures with known answers.
    cargo test -p oblique-image --tests -- --nocapture
    # The cook crate cooks without a GPU. Its sidecar client is held against the real sidecar through
    # uv (CI has it): ping, the op catalogue, a debug_echo and a masked cook round trip byte for
    # byte, and the errors it names, on stand-ins for the sidecar that die or never answer. Its cook
    # is held to small documents with known answers, and to the pinned TypeScript's on the dumps in
    # crates/oblique-cook/tests/parity/ (and story 2's, for WORKING). Those need the fonts of their
    # documents (Helvetica), which Ubuntu lacks: with no font they skip and say so, unless
    # OBLIQUE_REQUIRE_FONTS=1, which a developer's Mac sets (as it does OBLIQUE_REQUIRE_GPU) so
    # nothing skips silently there. Only the last step, compositing what was cooked, needs the GPU.
    OBLIQUE_REQUIRE_FONTS="${OBLIQUE_REQUIRE_FONTS:-$([ -z "${CI:-}" ] && echo 1)}" OBLIQUE_REQUIRE_GPU="${OBLIQUE_REQUIRE_GPU:-$([ -z "${CI:-}" ] && echo 1)}" cargo test -p oblique-cook --tests -- --nocapture
    # The render command, run as the built binary on every document with a cook dump (story 8): its PNG
    # equals the in-process render and the pinned TypeScript's export within the cook's composite limits, its colour
    # chunks match, and every refusal exits with its code and writes nothing. The tests that cook need
    # the GPU and the fonts like the ones above; the refusals that fail before the handler asks for a
    # GPU (a bad --set, -o not a PNG, no sidecar) run everywhere. `just render` runs the same binary
    # in the `render` profile, so its test builds that too.
    OBLIQUE_REQUIRE_FONTS="${OBLIQUE_REQUIRE_FONTS:-$([ -z "${CI:-}" ] && echo 1)}" OBLIQUE_REQUIRE_GPU="${OBLIQUE_REQUIRE_GPU:-$([ -z "${CI:-}" ] && echo 1)}" cargo test -p oblique-cli --tests -- --nocapture
    just docs-check
    ./node_modules/.bin/depcruise src
    just licences

# A capability is named only in its own file or folder; the leaks from before
# are listed in capability-leaks.toml, and that list only shrinks.
[group('quality')]
leaks *args:
    python3 scripts/capability-leaks.py {{args}}

# Writes the window-check projects again from the commands that build them: the names given
# (`depth-map`), or every one. Each is tests/window/fixtures/<name>.oblique with its picture files
# beside it, committed; its steps are in the project's Notes panel. `just check` fails when one is
# stale. Open it in the app (copy it to a scratch folder first: the checks write files beside it).
[group('dev')]
fixtures *names='all':
    FIXTURES="$(echo {{names}} | tr ' ' ',')" cargo test -p oblique-model --lib fixtures::

# A fresh copy of one window-check project, with its picture folders, in ~/Desktop/Oblique
# checks/<name>/, shown in Finder. The checks write files beside it, so the committed fixture stays
# clean. Running it again replaces that copy. `just window-check depth-map`
[group('dev')]
window-check name:
    #!/usr/bin/env bash
    set -euo pipefail
    src="tests/window/fixtures"
    [ -f "$src/{{name}}.oblique" ] || { echo "no fixture $src/{{name}}.oblique"; exit 1; }
    dest="$HOME/Desktop/Oblique checks/{{name}}"
    rm -rf "$dest" && mkdir -p "$dest"
    for f in "$src/{{name}}".*; do cp -R "$f" "$dest/"; done
    open -R "$dest/{{name}}.oblique"
    echo "File > Open: $dest/{{name}}.oblique"

# Opt-in: every real project opens, saves (to memory) and reopens to the same tree. Takes
# colon-separated .oblique files and only reads them; needs `uv` for the op catalogue.
# `just coverage ~/Documents/v2-test.oblique`
[group('quality')]
coverage files:
    OBLIQUE_FILES="{{files}}" cargo test -p oblique-model --lib real_projects -- --ignored --nocapture

# Licence check (also part of `check`). Reads files only, no network. Re-resolve with
# `preset-compliance licences scan` after changing dependencies.
[group('quality')]
licences:
    preset-compliance licences check

# Epic 29 story 2: the parity renders to judge by eye. For each parity dump, the pinned TypeScript compositor's,
# the render crate's and their difference side by side, written to ~/Desktop/Claude/oblique-render-parity/
# with a README saying what to look for. Needs a GPU. `just render-parity` or `just render-parity text-overflow`
[group('eval')]
render-parity *names:
    #!/usr/bin/env bash
    set -euo pipefail
    out="$HOME/Desktop/Claude/oblique-render-parity"
    mkdir -p "$out"
    cargo run -q -p oblique-render --example parity_sheet -- "$out" {{names}}
    open "$out"

# Writes the generated parity document again (crates/oblique-render/tests/docs/render-parity.oblique and
# its pictures). `just check` fails when the committed one is stale.
[group('dev')]
render-parity-doc:
    RENDER_PARITY_DOC=write cargo test -p oblique-render --test gen_doc

# Epic 29 story 3: the rasterisers' parity renders to judge by eye. For each rasteriser call the
# cook made, the pinned TypeScript's output, the raster crate's and their amplified difference side by side, one
# contact sheet per document, written to ~/Desktop/Claude/oblique-raster-parity/ with a README
# saying what to look for. No GPU needed. `just raster-parity` or `just raster-parity text-overflow`
[group('eval')]
raster-parity *names:
    #!/usr/bin/env bash
    set -euo pipefail
    out="$HOME/Desktop/Claude/oblique-raster-parity"
    mkdir -p "$out"
    cargo run -q -p oblique-raster --example parity_sheet -- "$out" {{names}}
    open "$out"

# Writes the generated rasteriser parity document again (crates/oblique-raster/tests/docs/
# raster-parity.oblique and its pictures). `just check` fails when the committed one is stale.
[group('dev')]
raster-parity-doc:
    RASTER_PARITY_DOC=write cargo test -p oblique-raster --test gen_doc

# Epic 29 story 4: the picture decoder's parity renders to judge by eye. For each recorded source and
# cook size, the pinned TypeScript's draw, the image crate's and their amplified difference side by side, written to
# ~/Desktop/Claude/oblique-image-parity/ with a README saying what to look for. No GPU needed.
# `just image-parity` or `just image-parity image-parity`
[group('eval')]
image-parity *names:
    #!/usr/bin/env bash
    set -euo pipefail
    out="$HOME/Desktop/Claude/oblique-image-parity"
    mkdir -p "$out"
    cargo run -q --release -p oblique-image --example parity_sheet -- "$out" {{names}}
    open "$out"

# Writes the generated image parity document again (crates/oblique-image/tests/docs/image-parity.oblique).
# `just check` fails when the committed one is stale. The pictures are `image-parity-pictures`.
[group('dev')]
image-parity-doc:
    IMAGE_PARITY_DOC=write cargo test -p oblique-image --test gen_doc

# Writes the image parity document's pictures again (crates/oblique-image/tests/docs/image-parity.assets/),
# with Pillow through uv: JPEG orientations 1 to 8, wide-gamut and grey profiles (built by the script),
# PNGs with a profile, a gamma and an EXIF chunk, 16-bit, grey, palette, low alpha, and progressive.
# The CMYK JPEG goes to `tests/refused/`.
# Pillow's bytes differ between machines, so `just check` doesn't regenerate them; if the sizes change,
# run `just image-parity-doc` after.
[group('dev')]
image-parity-pictures:
    uv run crates/oblique-image/tests/make_pictures.py

# Epic 29 story 8: render a document to a PNG from the terminal. Paths are the caller's, so a
# relative one means the folder the command was typed in. `--set` changes the copy in memory only.
# `just render piece.oblique -o frame.png --set /layers/<id>/<modifier>/params.progress=0.4`
# Runs the `render` profile (optimised, with debug assertions, so the dev sidecar through uv is
# found; see Cargo.toml). Find a path with `cargo run -q -p oblique-cli -- read <file>`.
[group('dev')]
[no-cd]
[positional-arguments]
render file *args:
    cargo run -q --manifest-path "{{justfile_directory()}}/Cargo.toml" --profile render -p oblique-cli -- render "$@"

# Epic 29 story 8: the render command's renders to judge by eye. For each window fixture, today's
# export, `oblique render`'s PNG and their amplified difference side by side, and a strip of five
# frames from a loop over --set on blur-radius's radius, written to ~/Desktop/Claude/oblique-render-cli/
# with a README saying what to look for. Needs the sidecar (uv) and a GPU.
# `just render-cli-parity` or `just render-cli-parity text-overflow`
[group('eval')]
render-cli-parity *names:
    #!/usr/bin/env bash
    set -euo pipefail
    out="$HOME/Desktop/Claude/oblique-render-cli"
    mkdir -p "$out"
    cargo build -q -p oblique-cli --profile render
    cargo run -q -p oblique-cli --profile render --example cli_sheet -- "$out" {{names}}
    open "$out"

# Epic 29 story 5a: the headless cook's parity renders to judge by eye. For each parity dump, the pinned
# TypeScript's export, the crate's (cooked, then composited by the render crate) and their amplified difference
# side by side, and a contact sheet of the layers that differ, written to
# ~/Desktop/Claude/oblique-cook-parity/ with a README saying what to look for. Needs the sidecar
# (uv) and a GPU. `just cook-parity` or `just cook-parity cook-parity`
[group('eval')]
cook-parity *names:
    #!/usr/bin/env bash
    set -euo pipefail
    out="$HOME/Desktop/Claude/oblique-cook-parity"
    mkdir -p "$out"
    cargo run -q -p oblique-cook --example parity_sheet -- "$out" {{names}}
    open "$out"

# Epic 29 story 7: the Rust export's renders to judge by eye. For each document with a proof dump, the
# plain Export PNG and four Export Proof… sets as the pinned webview export made them, as the Rust
# export (`export_document`, the path the menu runs) makes them, and their brightened difference, plus
# a close-up of the top-left registration mark, written to ~/Desktop/Claude/oblique-export-rust/ with a
# README saying what to look for. Needs the sidecar (uv), the fonts of the documents and a GPU.
# `just export-parity` or `just export-parity text-overflow`
[group('eval')]
export-parity *names:
    #!/usr/bin/env bash
    set -euo pipefail
    out="$HOME/Desktop/Claude/oblique-export-rust"
    mkdir -p "$out"
    cargo run -q -p oblique-render --example export_sheet -- "$out" {{names}}
    open "$out"

# Writes the generated cook parity document again (crates/oblique-cook/tests/docs/cook-parity.oblique,
# its pictures and the bake of its locked layer). `just check` fails when the committed one is stale.
[group('dev')]
cook-parity-doc:
    COOK_PARITY_DOC=write cargo test -p oblique-cook --test gen_doc

# Depth model, CPU against CoreML (Epic 17 story 5, depth-map.md): load time, median of 10 after 2
# warm-ups, CoreML node coverage and how far the maps differ, on three inputs made from one photo.
# Writes the maps and diffs as PNGs. Weights are never in the repo: `--model-dir <folder>` holds
# model.onnx and is downloaded there when missing (default ~/.cache/oblique-bench/); `--out <folder>`
# says where the PNGs go. `just bench-depth ~/Pictures/photo.jpg`
[group('eval')]
bench-depth image *args:
    PYTHONPATH=sidecar uv run --project sidecar python -m bench.depth_providers "{{absolute_path(image)}}" {{args}}

# Window tests (tests/window/*.toml) against a debug bundle, through the menu bar, with the
# app in the background. Needs `app-smoke` (`just build` in its repo) and a logged-in session,
# so it isn't part of `check`. Quit Oblique and `just run` first: it refuses to start while a
# copy is open. Its own target dir (target/smoke), so it doesn't rebuild over the dev binary.
# A debug bundle starts its sidecar through uv in this checkout's sidecar/ (the path is baked
# in at build time), so `just install` must have run; the empty sidecar/dist/ is made because
# tauri-build wants bundle.resources to exist. The tests open a copy of tests/window in a temp
# folder, since a document's checks write files beside it. The bundle has the real app's
# identifier, so it shares its data: the recent documents, the window state, the trusted
# scripts, the font preferences and the webview's storage (the panels) are kept before the run
# and put back after it.
# `just smoke` runs the window tests; `just smoke --only "undo"` runs those whose name has "undo".
[group('quality')]
[positional-arguments]
smoke *args:
    #!/usr/bin/env bash
    set -euo pipefail
    # The restore below would overwrite a running copy's data, and app-smoke refuses to start beside one anyway.
    if pgrep -x oblique >/dev/null; then echo "Oblique is running (the app or just run): quit it first" >&2; exit 1; fi
    mkdir -p sidecar/dist/oblique-sidecar
    CARGO_TARGET_DIR="{{justfile_directory()}}/target/smoke" pnpm tauri build --debug --bundles app
    data="$HOME/Library/Application Support/nz.preset.oblique"
    web="$HOME/Library/WebKit/nz.preset.oblique"
    work="$(mktemp -d "${TMPDIR:-/tmp}/oblique-smoke.XXXXXX")"
    mkdir -p "$data" "$web" "$work/data" "$work/web" "$work/plans"
    rsync -a --exclude models "$data/" "$work/data/"
    rsync -a "$web/" "$work/web/"
    restore() {
        rsync -a --delete --exclude models "$work/data/" "$data/"
        rsync -a --delete "$work/web/" "$web/"
        rm -r "$work"
    }
    trap restore EXIT
    cp -R tests/window/. "$work/plans/"
    app-smoke run --app "target/smoke/debug/bundle/macos/Oblique.app" "$@" "$work/plans"

# Fix lint/format issues in place (hooks only ever check; this writes).
[group('quality')]
fmt:
    ./node_modules/.bin/biome check --write .
    uv run --project sidecar ruff check --fix .
    uv run --project sidecar ruff format .

[unix]
[group('build')]
build:
    #!/usr/bin/env bash
    set -euo pipefail
    rm -rf sidecar/dist sidecar/build
    # --hidden-import: `ops/_kernels.py` (Epic 19) imports `oblique_kernels`
    # at module load, but nothing in main.py's import graph reaches
    # `_kernels` yet (story 2 wires a real kernel-backed op) — PyInstaller's
    # static analyser can't see it, so it's named explicitly. The script layer (sketchbook story 1)
    # imports a person's own file in the frozen worker: `oblique_sketch` and `script` are collected whole,
    # and the standard modules a sketch is likely to reach for are named so they are in the bundle.
    (cd sidecar && uv run --group build pyinstaller --name oblique-sidecar --onedir --distpath dist --workpath build --specpath build --hidden-import oblique_kernels --collect-submodules oblique_sketch --collect-submodules script --hidden-import math --hidden-import random --hidden-import itertools --hidden-import functools --hidden-import dataclasses --hidden-import colorsys --hidden-import collections --hidden-import time --noconfirm main.py)
    pnpm tauri build
    # tauri-bundler's ad-hoc signing doesn't reseal correctly once
    # bundle.resources adds a nested executable + dylib tree (sidecar-dist/)
    # — codesign --verify fails ("code has no resources but signature
    # indicates they must be present") even on the untouched build output.
    # That's what macOS shows to end users as "app is damaged" once
    # quarantined, not a Gatekeeper policy prompt. Re-sign deep + force to
    # reseal all resources under one valid (still ad-hoc, still
    # unnotarized) signature. Found 2026-07-10, Epic 14.
    product=$(node -p "require('./src-tauri/tauri.conf.json').productName")
    codesign --deep --force --sign - "target/release/bundle/macos/${product}.app"

# Windows installer (NSIS), on the build PC. The freeze leaves onnxruntime out: AI is Mac-only
# (platform-support.md, decision 4), so Windows has no use for it, and without it the MSVC runtime
# swap (onnxruntime 1.23 needed 14.40 or later where uv's Python bundles 14.29, "DLL
# initialization routine failed", found 2026-10-29) is not needed either. The Python is the same
# as on the Mac: it imports onnxruntime only when a model session is built, so the sidecar starts
# and serves every other request without it (sidecar/tests/test_without_onnxruntime.py).
[windows]
[group('build')]
build:
    Remove-Item -Recurse -Force sidecar/dist, sidecar/build -ErrorAction SilentlyContinue
    cd sidecar; uv run --group build pyinstaller --name oblique-sidecar --onedir --distpath dist --workpath build --specpath build --hidden-import oblique_kernels --collect-submodules oblique_sketch --collect-submodules script --hidden-import math --hidden-import random --hidden-import itertools --hidden-import functools --hidden-import dataclasses --hidden-import colorsys --hidden-import collections --hidden-import time --exclude-module onnxruntime --noconfirm main.py; if ($LASTEXITCODE) { exit $LASTEXITCODE }
    pnpm tauri build --bundles nsis

# Friends build (Epic 14): zipped .app + README + LICENSE + THIRD-PARTY-NOTICES.txt. Unsigned — see epic doc.
[group('build')]
package: build
    #!/usr/bin/env bash
    set -euo pipefail
    product=$(node -p "require('./src-tauri/tauri.conf.json').productName")
    version=$(node -p "require('./package.json').version")
    outdir="dist-friends-build"
    rm -rf "$outdir"
    mkdir -p "$outdir"
    cp -R "target/release/bundle/macos/${product}.app" "$outdir/"
    sed "s/{{"{{"}}PRODUCT_NAME{{"}}"}}/${product}/g" packaging/friends-build-README.txt > "$outdir/README.txt"
    cp LICENSE "$outdir/"
    # Every shipped package's licence text, from the licence lock, with
    # the PyInstaller bootloader added through [notices] extras.
    preset-compliance notices --title "${product}: third-party notices" --out "$outdir/THIRD-PARTY-NOTICES.txt"
    # ditto, not zip, for the .app itself — plain `zip` doesn't reliably
    # preserve the resource-fork/xattr metadata a code signature depends
    # on and is the classic cause of "app is damaged" after unzip. The
    # plain text files have no such concerns, so a regular `zip -q` append
    # after is fine for those.
    (cd "$outdir" && \
        ditto -c -k --keepParent "${product}.app" "${product}-v${version}.zip" && \
        zip -q "${product}-v${version}.zip" README.txt LICENSE THIRD-PARTY-NOTICES.txt)
    # A SHA-256 beside the zip, so a download can be checked against the
    # sum published on the app page. Family requirement, 2026-11-03.
    (cd "$outdir" && shasum -a 256 "${product}-v${version}.zip" > SHA256SUMS)
    echo "Packaged: $outdir/${product}-v${version}.zip (sum in $outdir/SHA256SUMS)"

# Wraps a setup.exe built on the Windows PC into the Windows release zip. Builds nothing.
[group('build')]
package-windows setup_exe:
    #!/usr/bin/env bash
    set -euo pipefail
    product=$(node -p "require('./src-tauri/tauri.conf.json').productName")
    version=$(node -p "require('./package.json').version")
    # GitHub turns spaces in an asset's name into dots, which breaks SHA256SUMS
    # and Proforma's pattern: names use Map-and-Territory, not Map & Territory.
    name=$(echo "$product" | sed 's/ & /-and-/g; s/ /-/g')
    src="{{setup_exe}}"
    [ -f "$src" ] || { echo "No such file: $src" >&2; exit 1; }
    case "$(basename "$src")" in
        *"_${version}_"*) ;;
        *) echo "$(basename "$src") doesn't contain version ${version}: build the installer on the PC from the release tag." >&2; exit 1 ;;
    esac
    outdir="dist-windows"
    zip="${name}-v${version}-windows-x64.zip"
    rm -rf "$outdir"
    mkdir -p "$outdir"
    cp "$src" "$outdir/${name}-v${version}-windows-x64-setup.exe"
    sed "s/{{"{{"}}PRODUCT_NAME{{"}}"}}/${product}/g" packaging/windows-README.txt > "$outdir/README.txt"
    cp LICENSE "$outdir/"
    # Every shipped package's licence text, from the licence lock.
    preset-compliance notices --title "${product}: third-party notices" --out "$outdir/THIRD-PARTY-NOTICES.txt"
    (cd "$outdir" && zip -q "$zip" "${name}-v${version}-windows-x64-setup.exe" README.txt LICENSE THIRD-PARTY-NOTICES.txt)
    # A SHA-256 beside the zip, so a download can be checked against the
    # sum published on the app page. Family requirement, 2026-11-03.
    (cd "$outdir" && shasum -a 256 "$zip" > SHA256SUMS)
    echo "Packaged: $outdir/$zip (sum in $outdir/SHA256SUMS)"

# Take every dependency update the version ranges allow into the lockfiles,
# and rescan the licence lock. `release` runs it first.
[group('build')]
update:
    pnpm update --no-save
    cargo update
    cargo update --manifest-path sidecar/kernels/Cargo.toml
    cd sidecar && uv lock --upgrade
    preset-compliance licences scan

# Version, changelog, commit and tag from the conventional commits since the last
# tag (knope.toml). Push stays by hand.
# Runs `update` first, and stops if that moved anything.
[group('build')]
release:
    #!/usr/bin/env bash
    set -euo pipefail
    just update
    if [ -n "$(git status --porcelain)" ]; then
        git status --short
        echo 'Release stopped: commit the dependency updates first (just check, then chore(deps)).' >&2
        exit 1
    fi
    knope release

# What `release` would do, without touching anything.
[group('build')]
release-preview:
    knope release --dry-run
