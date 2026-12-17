import { PropertyPanel } from '@preset.nz/facets';
import { Icons } from '@preset.nz/ux-kit';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { useEffect, useMemo, useState } from 'react';
import { PathField } from '@/components/ui/path-field';
import { stackControlsDisabled } from '@/panels/stack/lockUi';
import { registerScriptScope, scriptScopeKey } from '@/panels/stack/modifierScope';
import { useProjectMetaStore } from '@/project/projectMeta';
import { hasUrlScheme, resolveSourcePath } from '@/project/resolvePath';
import { useSceneStore } from '@/scene/store';
import type { PixelNode, ScriptGenerator } from '@/scene/types';
import { scriptTrust } from '@/scripts/scriptIpc';
import { type ScriptError, useScriptStatusStore } from '@/scripts/scriptStatus';
import { useImageSectionStore } from './imageSectionCollapse';
import { PaletteSection, SpritesSection } from './ScriptSprites';

const NO_PARAMS: never[] = [];
const NO_LOG: [string, string][] = [];

/** The file's name, for a sentence. */
function nameOf(path: string): string {
  return path.slice(path.lastIndexOf('/') + 1);
}

/**
 * A script layer's source (sketchbook story 1): the class's name, the file it reads, the params
 * the file declares (fields built from `script.describe`, which Rust holds), then Seed, Units,
 * Colour and Line width, the error when there is one and the last run's log. The webview runs and
 * describes nothing: this shows what Rust reported in `script-status`.
 */
export function ScriptInspector({ node }: { node: PixelNode & { generator: ScriptGenerator } }) {
  const locked = stackControlsDisabled(node);
  const collapsed = useImageSectionStore((s) => s.collapsed);
  const toggle = useImageSectionStore((s) => s.toggle);
  const status = useScriptStatusStore((s) => s.byLayer[node.id]);
  const projectPath = useProjectMetaStore((s) => s.path);
  const [logOpen, setLogOpen] = useState(false);
  const generator = node.generator;
  const describe = status?.describe;
  // the scope is made from the file's declarations, so it is registered before the panel looks it up
  const params = describe?.params ?? NO_PARAMS;
  const scopeKey = scriptScopeKey(node.id);
  useMemo(() => registerScriptScope(node.id, params), [node.id, params]);

  const resolved = resolveSourcePath(generator.file, projectPath);
  const resolvedPath = resolved.kind === 'file' ? resolved.absPath : null;
  const heading = describe?.class ?? nameOf(generator.file);
  const error = status?.error;
  // a file Rust can't find is the field's, not a script error: the field's own Missing tag carries it
  const missing = error?.code === 'missing';
  const [refusal, setRefusal] = useState<string | null>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: a new file or layer clears what was refused of the last one
  useEffect(() => setRefusal(null), [node.id, generator.file]);

  function relink(typed: string | null) {
    if (typed === null) return; // an emptied field puts the old path back
    if (hasUrlScheme(typed)) {
      setRefusal('A script has to be a file on this Mac');
      return;
    }
    setRefusal(null);
    useSceneStore.getState().setScriptFile(node.id, typed);
  }

  return (
    <div className="rounded border border-neutral-800 bg-neutral-900/40">
      <button
        type="button"
        onClick={toggle}
        aria-expanded={!collapsed}
        aria-label={collapsed ? `Expand ${heading}` : `Collapse ${heading}`}
        title={describe?.description}
        className="flex w-full items-center gap-1 px-3 pt-2 pb-1 text-left text-[11px] font-semibold uppercase tracking-wider text-muted-foreground hover:text-neutral-200"
      >
        {collapsed ? <Icons.CaretRightIcon size={14} /> : <Icons.CaretDownIcon size={14} />}
        {heading}
      </button>
      {!collapsed && (
        <div className="flex flex-col gap-2 pb-3 text-xs">
          <div className="flex flex-col gap-1 px-3">
            <PathField
              label="File"
              value={generator.file}
              onCommit={locked ? undefined : relink}
              status={refusal ? 'invalid' : missing ? 'missing' : 'ok'}
              message={refusal ?? undefined}
              title={resolvedPath ?? undefined}
            />
            <div className="flex gap-2">
              <button
                type="button"
                disabled={resolvedPath === null || missing}
                onClick={() => {
                  if (resolvedPath) void revealItemInDir(resolvedPath);
                }}
                className="rounded border border-neutral-700 px-2 py-1 text-neutral-200 hover:bg-neutral-800 disabled:opacity-50"
              >
                Reveal in Finder
              </button>
            </div>
          </div>
          {error && !missing && (
            <ScriptErrorLine error={error} layerId={node.id} file={generator.file} />
          )}
          <PropertyPanel
            scopeKey={scopeKey}
            selection={{ nodeId: node.id, modId: generator.id }}
            ctx={null}
            readOnly={locked}
            emptyState={null}
          />
          <SpritesSection node={node} locked={locked} log={status?.log ?? NO_LOG} />
          <PaletteSection node={node} locked={locked} />
          {status && status.log.length > 0 && (
            <div className="px-3">
              <button
                type="button"
                onClick={() => setLogOpen((v) => !v)}
                aria-expanded={logOpen}
                className="flex items-center gap-1 text-neutral-400 hover:text-neutral-200"
              >
                {logOpen ? <Icons.CaretDownIcon size={12} /> : <Icons.CaretRightIcon size={12} />}
                Log
              </button>
              {logOpen && (
                <ul className="mt-1 flex flex-col gap-0.5 font-mono text-[11px]">
                  {status.log.map(([level, text], i) => (
                    <li
                      // biome-ignore lint/suspicious/noArrayIndexKey: a log is append-only text, never reordered
                      key={i}
                      className={level === 'warn' ? 'text-amber-400' : 'text-neutral-300'}
                    >
                      {text}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** The failure that blanked the layer: its words and `file:line` in the error colour, or the question an untrusted script asks. */
function ScriptErrorLine({
  error,
  layerId,
  file,
}: {
  error: ScriptError;
  layerId: string;
  file: string;
}) {
  if (error.code === 'untrusted') {
    return (
      <div className="flex flex-col gap-1 px-3">
        <span className="text-amber-400">
          Run this script? {nameOf(file)} hasn't run on this Mac.
        </span>
        <div>
          <button
            type="button"
            onClick={() => void scriptTrust(layerId)}
            className="rounded border border-neutral-700 px-2 py-1 text-neutral-200 hover:bg-neutral-800"
          >
            Run
          </button>
        </div>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-0.5 px-3 text-red-400">
      <span>{error.message}</span>
      {error.file && (
        <span className="font-mono text-[11px]">
          {nameOf(error.file)}
          {error.line ? `:${error.line}` : ''}
        </span>
      )}
    </div>
  );
}
