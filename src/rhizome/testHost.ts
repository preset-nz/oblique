/**
 * A fake document host for the tests: the commands moved so far (`layer.add`, `layer.remove`,
 * `layer.reorder`, `layer.duplicate`, `values.set`, `text.set`, `document.set_size`,
 * `vector.*`, `text.to_outlines`, `layer.set_source`, `modifier.*`, `mask.*`, `document.set_background`,
 * `document.set_note`, `layer.set_state`, undo and redo, gestures), applied to rows built with the
 * adapter's `rowsFromScene`, and emitted as updates before the command answers, as Tauri
 * does. A stand-in for crates/oblique-model, whose own tests hold the real rules.
 *
 * Opening, saving and New are app-kit's, in Rust, so they are not commands the webview sends:
 * `openFile`, `newFile` and `saveFile` play what the document host does for them, in its order
 * (status events, then `document-opened` or `document-saved`).
 */
import { textLabel } from '@/scene/store';
import type { Scene, SceneNode } from '@/scene/types';
import {
  firstDifference,
  isSet,
  layerPath,
  layerRows,
  modifierPath,
  PARAM_PREFIX,
  rowsFromScene,
  val,
} from './adapter';
import type {
  Opened,
  Ran,
  RhizomeBackend,
  Row,
  Saved,
  Status,
  Stepped,
  Unlisten,
  Update,
  View,
} from './transport';

const clone = <T>(x: T): T => structuredClone(x);

/** What `values.set` takes on a layer, and what it sends to `text.set` (crates/oblique-model). */
const LAYER_KEYS = [
  'transform2d.position',
  'transform2d.scale',
  'transform2d.rotation',
  'label',
  'visible',
  'blendMode',
  'opacity',
  'output',
];
/** `SCRIPT_KEYS` in `crates/oblique-model/src/lib.rs`. */
const SCRIPT_KEYS = ['params', 'seed', 'units', 'colour', 'lineWidth', 'palette'];
const TEXT_KEYS = [
  'content',
  'font',
  'fontSize',
  'tracking',
  'kerning',
  'lineHeight',
  'align',
  'fill',
  'stroke',
  'position',
];

const EMPTY_SCENE: Scene = {
  id: 'new',
  nodes: [],
  cameras: [],
  defaultCameraId: null,
  resolution: 'working',
  documentSize: [0, 0],
};

type Binding = NonNullable<Row['bindings']>[number];

/** A modifier's binding on one slot (`mask` or `driver`): each has its own, side by side. */
const slotOf = (row: Row, slot: string): Binding | undefined =>
  row.bindings?.find((b) => b.on.slot === slot);

/** Binds a slot, replacing what was on it and leaving the other slot alone. */
function setSlot(row: Row, binding: Binding): void {
  const others = (row.bindings ?? []).filter((b) => b.on.slot !== binding.on.slot);
  row.bindings = [...others, binding];
}

/** Takes one slot's binding off, and the list with it when nothing is left. */
function dropSlot(row: Row, slot: string): void {
  const kept = (row.bindings ?? []).filter((b) => b.on.slot !== slot);
  if (kept.length > 0) row.bindings = kept;
  else delete row.bindings;
}

/** What a saved fake document starts with: anything else (an old JSON project) is refused. */
const MARK = 'fake-rhizome';

export class FakeHost implements RhizomeBackend {
  rows: Map<string, Row>;
  seq = 1;
  generation = 0;
  /** Every call, in the order it reached the host. */
  trace: string[] = [];
  /** The commands run, with their payloads. */
  runs: { id: string; payload: unknown; coalesce?: string }[] = [];
  inited: unknown[] | null = null;
  /** The op catalogue `init` was given: where `modifier.add` takes its defaults, as Rust does. */
  catalogue: {
    name: string;
    params?: { name: string; default?: unknown }[];
    drivers?: { kind: string }[];
  }[] = [];
  messages: string[] = [];
  /** The files, by path: what `saveAs` writes and `open` reads. Shared between hosts in a test. */
  disk = new Map<string, string>();
  /** The document's file and whether it has changes since it was saved or made. */
  path: string | null = null;
  unsaved = false;
  /**
   * A file held until the catalogue arrives (relaunch restore, a cold Finder open): Rust opens
   * it inside `init`, before the webview's `init` call returns.
   */
  heldOpen: string | null = null;
  /**
   * Rust emits a held file's events after `init` has answered rather than inside it (Tauri
   * orders an event against a command's reply no more than this): `delay` ms after.
   */
  lateHeldEvents: number | null = null;
  /** What the next `openFile` reports the load couldn't take as written. */
  issues: Opened['issues'] = [];
  /** Held until released: lets a test keep a command in flight. */
  hold: Promise<void> | null = null;
  /** Command ids that fail. */
  reject = new Set<string>();
  /**
   * What Rust decides besides the path and size when `layer.set_source` brings a different
   * size (the fit and the mask refits, which only the Rust tests hold the rules for): a test
   * supplies the outcome it wants the webview to apply.
   */
  decided: ((layer: Row, rows: Map<string, Row>, size: [number, number]) => void) | null = null;

  /**
   * What Rust decides besides the size when `document.set_size` changes it (the placements that
   * keep text and vector layers in place, layer-overflow.md; only the Rust tests hold the rule):
   * a test supplies the outcome it wants the webview to apply.
   */
  resized: ((rows: Map<string, Row>, from: [number, number], to: [number, number]) => void) | null =
    null;

  private onCommit: ((u: Update) => void)[] = [];
  private onState: ((s: Status) => void)[] = [];
  private onStep: ((s: Stepped) => void)[] = [];
  private onOpened: ((o: Opened) => void | Promise<void>)[] = [];
  private onSaved: ((s: Saved) => void | Promise<void>)[] = [];
  private sentStatus: string | null = null;
  private undos: Map<string, Row>[] = [];
  private redos: Map<string, Row>[] = [];
  private gesture: { token: number; saved: boolean } | null = null;
  private tokens = 0;

  constructor(readonly scene: Scene) {
    this.rows = rowsFromScene(scene);
  }

  /** A saved document holding `scene`, as `saveAs` would write it. */
  static fileOf(scene: Scene): string {
    return JSON.stringify({ rhizome: MARK, rows: [...rowsFromScene(scene).values()] });
  }

  // ---------------------------------------------------------------- the host

  async init(ops: unknown[]): Promise<boolean> {
    this.trace.push('init');
    this.inited = ops;
    this.catalogue = ops as typeof this.catalogue;
    const held = this.heldOpen;
    this.heldOpen = null;
    if (!held) return false;
    if (this.lateHeldEvents === null) {
      await this.openFile(held);
    } else {
      void this.openFile(held, true);
    }
    return true;
  }
  async connect(): Promise<void> {
    this.trace.push('connect');
    this.emitStatus();
  }
  async view(): Promise<View> {
    this.trace.push('view');
    return {
      seq: this.seq,
      generation: this.generation,
      schema: null,
      rows: clone([...this.rows.values()]),
    };
  }
  async status(): Promise<Status> {
    return this.statusNow();
  }
  private statusNow(): Status {
    return {
      title: this.path ?? 'Untitled',
      path: this.path,
      unsaved: this.unsaved,
      undo: this.undos.length > 0 ? 'Undo' : null,
      redo: this.redos.length > 0 ? 'Redo' : null,
      gesture: this.gesture !== null,
      generation: this.generation,
    };
  }
  async begin(label: string): Promise<number> {
    this.trace.push(`begin:${label}`);
    this.gesture = { token: ++this.tokens, saved: false };
    return this.gesture.token;
  }
  async end(token: number): Promise<void> {
    this.trace.push(`end:${token}`);
    this.gesture = null;
  }
  async cancel(token: number): Promise<void> {
    this.trace.push(`cancel:${token}`);
    if (this.gesture?.saved) this.restore(this.undos.pop());
    this.gesture = null;
  }
  /**
   * File > Open, Open Recent, Revert, a Finder open: app-kit asks the document host to open
   * `path`. A file that isn't a rhizome document throws, with the open document untouched and
   * nothing emitted (app-kit shows the error). Otherwise the status events go first, then
   * `document-opened`, and the listeners are awaited (Tauri doesn't; a test needs to know the
   * webview is done).
   */
  async openFile(path: string, late = false): Promise<void> {
    this.trace.push(`open:${path}`);
    const text = this.disk.get(path);
    if (text === undefined) throw `${path}: no such file`;
    let doc: { rhizome?: string; rows?: Row[] } | null = null;
    try {
      doc = JSON.parse(text);
    } catch {
      doc = null;
    }
    if (doc?.rhizome !== MARK || !doc.rows) throw `${path}: not a rhizome document`;
    if (late) {
      // the document is replaced now; what the webview is told comes later
      const quiet = this.onState;
      this.onState = [];
      this.replaceWith(new Map(doc.rows.map((r) => [r.id, r])), path);
      this.onState = quiet;
      setTimeout(() => {
        this.sentStatus = null;
        this.emitStatus();
        for (const f of this.onOpened) void f({ issues: this.issues, path });
      }, this.lateHeldEvents ?? 0);
      return;
    }
    this.replaceWith(new Map(doc.rows.map((r) => [r.id, r])), path);
    await Promise.all(this.onOpened.map((f) => f({ issues: this.issues, path })));
  }
  /** File > New. */
  async newFile(): Promise<void> {
    this.trace.push('new');
    this.replaceWith(rowsFromScene({ ...EMPTY_SCENE, id: `new-${this.generation + 1}` }), null);
    await Promise.all(this.onOpened.map((f) => f({ issues: [], path: null })));
  }
  /**
   * File > Save and Save As…: app-kit asks the host to write `path` (it has added the extension).
   * The status events go first, then `document-saved` with the file the document had before.
   */
  async saveFile(path: string, held?: string[]): Promise<void> {
    this.trace.push(`save:${path}`);
    const previous = this.path;
    this.write(path);
    await Promise.all(this.onSaved.map((f) => f({ previous, path, ...(held ? { held } : {}) })));
  }
  /** `Document::save` on the document's own path, when there is one and something is unsaved. */
  async save(): Promise<boolean> {
    if (this.path === null || !this.unsaved) return false;
    await this.saveFile(this.path);
    return true;
  }
  private write(path: string): void {
    this.disk.set(path, JSON.stringify({ rhizome: MARK, rows: [...this.rows.values()] }));
    this.path = path;
    this.unsaved = false;
    this.emitStatus();
  }
  private replaceWith(rows: Map<string, Row>, path: string | null): void {
    this.rows = clone(rows);
    this.seq = 0;
    this.generation += 1;
    this.undos = [];
    this.redos = [];
    this.gesture = null;
    this.path = path;
    this.unsaved = false;
    this.emitStatus();
  }
  /** Status events as Pom sends them: only when it differs from what was last sent. */
  private emitStatus(): void {
    const s = this.statusNow();
    const key = JSON.stringify(s);
    if (key === this.sentStatus) return;
    this.sentStatus = key;
    for (const f of this.onState) f(s);
  }
  async log(message: string): Promise<void> {
    this.messages.push(message);
  }
  async onUpdate(f: (u: Update) => void): Promise<Unlisten> {
    this.onCommit.push(f);
    return () => undefined;
  }
  async onStatus(f: (s: Status) => void): Promise<Unlisten> {
    this.onState.push(f);
    return () => undefined;
  }
  async onHistoryStepped(f: (s: Stepped) => void): Promise<Unlisten> {
    this.onStep.push(f);
    return () => undefined;
  }
  async onDocumentOpened(f: (o: Opened) => void | Promise<void>): Promise<Unlisten> {
    this.onOpened.push(f);
    return () => undefined;
  }
  async onDocumentSaved(f: (s: Saved) => void | Promise<void>): Promise<Unlisten> {
    this.onSaved.push(f);
    return () => undefined;
  }

  /**
   * Edit > Undo or Redo, as Rust does it: the host steps (nothing while a gesture is open, which
   * keeps Undo disabled), the commit events go out, then `history-stepped`. Not queued behind the
   * webview's edits: the menu never goes through the channel.
   */
  async step(undid: boolean): Promise<void> {
    if (this.gesture) return;
    const ran = await this.run(undid ? 'edit.undo' : 'edit.redo');
    if (typeof ran === 'object' && 'committed' in ran) {
      for (const f of this.onStep) f({ undid, label: '' });
    }
  }

  async run(id: string, payload: unknown = {}, coalesce?: string): Promise<Ran> {
    this.trace.push(`run:${id}`);
    this.runs.push({ id, payload, coalesce });
    if (this.hold) await this.hold;
    if (this.reject.has(id)) throw new Error(`${id} refused`);
    const p = payload as Record<string, unknown>;
    switch (id) {
      case 'layer.add':
        return this.commit('New Layer', () => this.addLayer(p.node as SceneNode));
      case 'values.set':
        return this.commit('Set Values', () => {
          for (const c of p.changes as { at: string; key: string; value: unknown }[]) {
            this.setByNode(c.at, c.key, c.value);
          }
        });
      case 'text.set':
        return this.commit('Edit Text', () => {
          const row = this.at(p.at as string);
          if (val(row, 'state') === 'locked') throw new Error(`${p.at} is locked`);
          const patch = p.patch as Record<string, unknown>;
          const label = val(row, 'label');
          const before = textLabel(val(row, 'content') as string);
          for (const [k, v] of Object.entries(patch)) this.setValue(row, k, v);
          if (typeof patch.content === 'string' && label === before) {
            this.setValue(row, 'label', textLabel(patch.content));
          }
        });
      case 'layer.set_source':
        return this.commit('Replace Image', () => {
          const row = this.at(p.at as string);
          if (row.type !== 'pixel') throw new Error(`${p.at} isn't a pixel layer`);
          if (val(row, 'state') === 'locked') throw new Error(`${p.at} is locked`);
          row.refs = { ...row.refs, source: { file: p.sourcePath as string } };
          const size = p.sourceSize as [number, number] | undefined;
          const have = val(row, 'sourceSize') as [number, number];
          if (size && (size[0] !== have[0] || size[1] !== have[1])) {
            this.setValue(row, 'sourceSize', size);
            this.decided?.(row, this.rows, size);
          }
        });
      case 'layer.set_script_file':
        return this.commit('Relink Script', () => {
          const row = this.at(p.at as string);
          if (row.type !== 'pixel') throw new Error(`${p.at} isn't a pixel layer`);
          const script = this.rows.get(row.refs?.generator?.node ?? '');
          if (script?.type !== 'script') throw new Error(`${p.at} isn't a script layer`);
          if (val(row, 'state') === 'locked') throw new Error(`${p.at} is locked`);
          if ((p.file as string).trim() === '') throw new Error('a script layer needs a file');
          script.refs = { ...script.refs, file: { file: p.file as string } };
        });
      case 'layer.add_sprite':
        return this.commit('Add Sprite', () => {
          const { layer, script } = this.scriptOf(p.at as string);
          const sprites = [...(script.orders?.sprites ?? [])];
          let name: string;
          let ref: Pick<Row, 'refs' | 'bindings'>;
          if (typeof p.layer === 'string') {
            const source = this.at(p.layer);
            if (source.parent !== 'row:layers' || source.type !== 'pixel') {
              throw new Error(`${p.layer} isn't a pixel layer`);
            }
            if (source.id === layer.id || this.drives(layer.id, source.id)) {
              throw new Error(`${p.layer} already takes its look from ${layer.path}`);
            }
            name = String(val(source, 'label'));
            ref = { bindings: [{ on: { slot: 'layer' }, source: source.id, values: {} }] };
          } else {
            name = String(p.file).slice(String(p.file).lastIndexOf('/') + 1);
            ref = { refs: { file: { file: p.file as string } } };
          }
          const id = `sprite-${sprites.length}-${this.rows.size}`;
          const row: Row = {
            id: `row:${script.name}:${id}`,
            path: `${script.path}/${id}`,
            name: id,
            type: 'sprite',
            role: 'node',
            parent: script.id,
            ...ref,
          };
          this.setValue(row, 'name', name);
          this.rows.set(row.id, row);
          script.orders = { ...script.orders, sprites: [...sprites, row.id] };
        });
      case 'layer.remove_sprite':
        return this.commit('Remove Sprite', () => {
          const { script } = this.scriptOf(p.at as string);
          const sprites = [...(script.orders?.sprites ?? [])];
          const [gone] = sprites.splice(p.index as number, 1);
          if (!gone) throw new Error(`there is no sprite ${String(p.index)}`);
          this.rows.delete(gone);
          script.orders = { ...script.orders, sprites };
        });
      case 'layer.move_sprite':
        return this.commit('Reorder Sprites', () => {
          const { script } = this.scriptOf(p.at as string);
          const sprites = [...(script.orders?.sprites ?? [])];
          const [moved] = sprites.splice(p.index as number, 1);
          if (!moved) throw new Error(`there is no sprite ${String(p.index)}`);
          sprites.splice(Math.min(Math.max(p.to as number, 0), sprites.length), 0, moved);
          script.orders = { ...script.orders, sprites };
        });
      case 'layer.remove':
        return this.commit('Delete Layer', () => this.removeLayer(p.at as string));
      case 'layer.reorder': {
        const stack = this.layerStack(p.at as string);
        const to = Math.min(Math.max(p.to as number, 0), stack.length - 1);
        const row = this.at(p.at as string);
        if (stack.indexOf(row.id) === to) return 'nothing';
        return this.commit('Move Layer', () => {
          stack.splice(stack.indexOf(row.id), 1);
          stack.splice(to, 0, row.id);
          this.at('/layers').orders = { stack };
        });
      }
      case 'layer.duplicate':
        return this.commit('Duplicate Layer', () =>
          this.duplicateLayer(
            p.at as string,
            p.id as string,
            p.modifierIds as string[],
            p.maskIds as (string | null)[],
            p.generatorId as string | undefined,
          ),
        );
      case 'modifier.add':
        return this.commit('Add Modifier', () =>
          this.addModifier(p.at as string, p.id as string, p.type as string, p.params),
        );
      case 'modifier.remove':
        return this.commit('Remove Modifier', () => {
          const { row, layer } = this.modifier(p.at as string);
          this.unlocked(layer);
          this.rows.delete(row.id);
          this.setOrder(
            layer,
            this.modifierOrder(layer).filter((id) => id !== row.id),
          );
        });
      case 'modifier.reorder': {
        const { row, layer } = this.modifier(p.at as string);
        this.unlocked(layer);
        const order = this.modifierOrder(layer);
        const to = Math.min(Math.max(p.to as number, 0), order.length - 1);
        if (order.indexOf(row.id) === to) return 'nothing';
        return this.commit('Move Modifier', () => {
          order.splice(order.indexOf(row.id), 1);
          order.splice(to, 0, row.id);
          this.setOrder(layer, order);
        });
      }
      case 'modifier.set':
        return this.commit('Set Modifier', () => {
          this.setModifierValue(p.at as string, p.key as string, p.value);
        });
      case 'mask.attach':
        return this.commit('Attach Mask', () => {
          const { row, layer } = this.modifier(p.at as string);
          this.unlocked(layer);
          const source = this.at(p.source as string);
          if (source.parent !== 'row:layers' || !['vector', 'text'].includes(source.type)) {
            throw new Error(`${p.source} can't be a mask`);
          }
          this.bindMask(row, source, [p.featherPx, p.expand, p.invert] as never, {
            space: p.space as string | undefined,
            attach: p.attachTransform,
          });
        });
      case 'mask.attach_layer':
        return this.commit('Mask from Layer', () => {
          const { row, layer } = this.modifier(p.at as string);
          this.unlocked(layer);
          const source = this.at(p.source as string);
          if (source.parent !== 'row:layers' || source.type !== 'pixel') {
            throw new Error(`${p.source} isn't a pixel layer`);
          }
          if (source.id === layer.id || this.drives(layer.id, source.id)) {
            throw new Error(`${p.source} depends on ${layer.path}`);
          }
          if (!['luminance', 'alpha'].includes(p.channel as string)) {
            throw new Error(`${p.channel} isn't a channel`);
          }
          const refId = (slotOf(row, 'mask')?.values?.refId as string | undefined) || row.name;
          setSlot(row, {
            on: { slot: 'mask' },
            source: source.id,
            values: { refId, channel: p.channel, low: p.low, high: p.high, invert: p.invert },
          });
        });
      case 'driver.attach':
        return this.commit('Follow Layer', () => {
          const { row, layer } = this.modifier(p.at as string);
          this.unlocked(layer);
          const op = this.catalogue.find((o) => `op.${o.name}` === row.type);
          if (!op?.drivers?.some((d) => d.kind === p.kind)) {
            throw new Error(`${row.type} offers no driver called ${String(p.kind)}`);
          }
          const source = this.at(p.source as string);
          if (source.parent !== 'row:layers' || source.type !== 'pixel') {
            throw new Error(`${p.source} isn't a pixel layer`);
          }
          if (source.id === layer.id || this.drives(layer.id, source.id)) {
            throw new Error(`${p.source} already takes its look from ${layer.path}`);
          }
          if (!['luminance', 'alpha'].includes(p.channel as string)) {
            throw new Error(`${p.channel} isn't a channel`);
          }
          setSlot(row, {
            on: { slot: 'driver' },
            source: source.id,
            values: {
              kind: p.kind,
              channel: p.channel,
              low: p.low,
              high: p.high,
              invert: p.invert,
            },
          });
        });
      case 'driver.detach':
        return this.commit('Stop Following Layer', () => {
          const { row, layer } = this.modifier(p.at as string);
          this.unlocked(layer);
          if (!slotOf(row, 'driver')) throw new Error(`${p.at} follows no layer`);
          dropSlot(row, 'driver');
        });
      case 'mask.detach':
        return this.commit('Remove Mask', () => {
          const { row, layer } = this.modifier(p.at as string);
          this.unlocked(layer);
          if (!slotOf(row, 'mask')) throw new Error(`${p.at} has no mask`);
          dropSlot(row, 'mask');
        });
      case 'mask.set_space': {
        const { row, layer } = this.modifier(p.at as string);
        this.unlocked(layer);
        const b = slotOf(row, 'mask');
        if (!b) throw new Error(`${p.at} has no mask`);
        if (this.rows.get(b.source)?.type === 'pixel')
          throw new Error(`${p.at} is driven by a layer`);
        if ((b.values?.space === 'node') === (p.space === 'node')) return 'nothing';
        return this.commit('Mask Follows Layer', () => {
          const source = this.rows.get(b.source) as Row;
          const v = b.values ?? {};
          this.bindMask(row, source, [v.featherPx, v.expand, v.invert] as never, {
            space: p.space === 'node' ? 'node' : undefined,
            attach: p.space === 'node' ? this.transformOf(layer) : undefined,
          });
        });
      }
      case 'mask.from_marquee':
        return this.commit('Mask from Selection', () => this.maskFromMarquee(p));
      case 'selection.save':
        return this.commit('Save Selection', () => this.addSelectionLayer(p));
      case 'vector.set_paths':
        return this.commit('Edit Path', () => {
          this.setValue(this.vector(p.at as string), 'paths', p.paths);
        });
      case 'vector.set_fill_rule':
        return this.commit('Fill Rule', () => {
          if (!['nonzero', 'evenodd'].includes(p.fillRule as string)) {
            throw new Error(`${p.fillRule} isn't a fill rule`);
          }
          this.setValue(this.vector(p.at as string), 'fillRule', p.fillRule);
        });
      case 'text.to_outlines':
        return this.commit('Convert to Outlines', () =>
          this.textToOutlines(p.at as string, p.id as string, p.paths),
        );
      case 'document.set_size':
        return this.commit('Document Size', () => {
          const doc = this.at('/document/document');
          const from = val(doc, 'documentSize') as [number, number];
          const to = p.size as [number, number];
          this.setValue(doc, 'documentSize', to);
          if (from[0] !== to[0] || from[1] !== to[1]) {
            // a generator layer's page is the document's: its size follows (Rust's set_document_size)
            for (const r of this.rows.values()) {
              if (r.type === 'pixel' && r.refs?.generator) this.setValue(r, 'sourceSize', to);
            }
            this.resized?.(this.rows, from, to);
          }
        });
      case 'document.set_background': {
        const doc = this.at('/document/document');
        const next = (p.background ?? null) as unknown;
        if (
          firstDifference(isSet(doc, 'background') ? val(doc, 'background') : null, next) === null
        ) {
          return 'nothing';
        }
        return this.commit('Background', () => {
          if (next === null) this.unset(doc, 'background');
          else this.setValue(doc, 'background', next);
        });
      }
      case 'document.set_note': {
        const doc = this.at('/document/document');
        const next = p.note as string;
        if (typeof next !== 'string') throw new Error('a note is text');
        if ((isSet(doc, 'note') ? val(doc, 'note') : '') === next) return 'nothing';
        return this.commit('Edit Note', () => {
          if (next === '') this.unset(doc, 'note');
          else this.setValue(doc, 'note', next);
        });
      }
      case 'layer.set_state': {
        const row = this.at(p.at as string);
        this.layerStack(p.at as string); // a layer directly under /layers
        if (!['active', 'locked'].includes(p.state as string)) {
          throw new Error(`${p.state} isn't a layer state`);
        }
        if (val(row, 'state') === p.state) return 'nothing';
        return this.commit(p.state === 'locked' ? 'Lock Layer' : 'Unlock Layer', () => {
          this.setValue(row, 'state', p.state);
        });
      }
      case 'edit.undo':
      case 'edit.redo': {
        const from = id === 'edit.undo' ? this.undos : this.redos;
        const to = id === 'edit.undo' ? this.redos : this.undos;
        const target = from.pop();
        if (!target) return 'nothing';
        to.push(clone(this.rows));
        this.restore(target);
        this.unsaved = true;
        this.emitStatus();
        return { committed: { seq: this.seq, label: id } };
      }
      default:
        throw new Error(`the fake host has no ${id}`);
    }
  }

  // ---------------------------------------------------------------- the rules

  private at(path: string): Row {
    const row = [...this.rows.values()].find((r) => r.path === path);
    if (!row) throw new Error(`${path} not found`);
    return row;
  }

  /** A script layer, and its script node: refused for another kind of layer and a locked one. */
  private scriptOf(path: string): { layer: Row; script: Row } {
    const layer = this.at(path);
    const script = this.rows.get(layer.refs?.generator?.node ?? '');
    if (layer.type !== 'pixel' || script?.type !== 'script') {
      throw new Error(`${path} isn't a script layer`);
    }
    if (val(layer, 'state') === 'locked') throw new Error(`${path} is locked`);
    return { layer, script };
  }

  private setValue(row: Row, key: string, value: unknown): void {
    row.values = { ...row.values, [key]: value };
    if (!row.set?.includes(key)) row.set = [...(row.set ?? []), key];
  }

  /** `modifier.set`'s rules, shared with `values.set` as the model shares them. */
  private setModifierValue(path: string, key: string, value: unknown): void {
    const { row, layer } = this.modifier(path);
    this.unlocked(layer);
    if (key !== 'enabled' && !key.startsWith(PARAM_PREFIX)) {
      throw new Error(`${key} isn't a modifier value`);
    }
    if (key === 'enabled' && typeof value !== 'boolean') throw new Error('not a bool');
    this.setValue(row, key, value);
  }

  /** One change of `values.set`, routed by its node as the model routes it. */
  private setByNode(path: string, key: string, value: unknown): void {
    const row = this.at(path);
    const isLayer = row.parent === 'row:layers' && ['pixel', 'vector', 'text'].includes(row.type);
    if (isLayer) {
      if (LAYER_KEYS.includes(key)) {
        if (key.startsWith('transform2d.')) this.unlocked(row);
        this.setValue(row, key, value);
        return;
      }
      if (TEXT_KEYS.includes(key)) throw new Error(`\`${key}\` is a text prop: use text.set`);
    } else if (
      row.type.startsWith('op.') &&
      this.rows.get(row.parent ?? '')?.parent === 'row:layers'
    ) {
      this.setModifierValue(path, key, value);
      return;
    } else if (row.type === 'script' && SCRIPT_KEYS.includes(key)) {
      this.unlocked(this.rows.get(row.parent ?? '') as Row);
      if (key === 'palette' && (value as unknown[]).length < 2)
        throw new Error('a palette needs at least two stops');
      this.setValue(row, key, value);
      return;
    }
    throw new Error(`${path}: \`${key}\` can't be set with values.set`);
  }

  private unset(row: Row, key: string): void {
    if (row.values) delete row.values[key];
    row.set = (row.set ?? []).filter((k) => k !== key);
  }

  private addLayer(node: SceneNode): void {
    if ([...this.rows.values()].some((r) => r.path === layerPath(node.id))) {
      throw new Error(`${node.id} already exists`);
    }
    const rows = layerRows(node, { maskRefs: {} } as Scene);
    for (const r of rows) this.rows.set(r.id, r);
    const layers = this.at('/layers');
    layers.orders = { stack: [rows[0].id, ...(layers.orders?.stack ?? [])] };
  }

  /** The row at `path`, which must be a layer; and the stack it sits in (a copy). */
  private layerStack(path: string): string[] {
    const row = this.at(path);
    if (row.parent !== 'row:layers') throw new Error(`${path} isn't a layer`);
    return [...(this.at('/layers').orders?.stack ?? [])];
  }

  /** `layer.remove`: the layer, its modifiers, and every binding sourced from it. */
  private removeLayer(path: string): void {
    const layer = this.at(path);
    this.layerStack(path);
    const gone = new Set([layer.id]);
    for (const r of this.rows.values()) if (r.parent === layer.id) gone.add(r.id);
    for (const id of gone) this.rows.delete(id);
    for (const r of this.rows.values()) {
      if (!r.bindings) continue;
      const kept = r.bindings.filter((b) => !gone.has(b.source));
      if (kept.length === r.bindings.length) continue;
      if (kept.length > 0) r.bindings = kept;
      else delete r.bindings;
    }
    const layers = this.at('/layers');
    layers.orders = { stack: (layers.orders?.stack ?? []).filter((id) => !gone.has(id)) };
  }

  /**
   * `layer.duplicate`, from the original's rows and the ids in the payload (copyNode's rules,
   * as Rust applies them): "<label> copy", active, in place, fresh modifier and mask ids, directly
   * above the original.
   */
  private duplicateLayer(
    path: string,
    id: string,
    modifierIds: string[],
    maskIds: (string | null)[],
    generatorId?: string,
  ): void {
    const src = this.at(path);
    const stack = this.layerStack(path);
    const mods = (src.orders?.modifiers ?? []).map((mid) => this.rows.get(mid) as Row);
    if (modifierIds.length !== mods.length || maskIds.length !== mods.length) {
      throw new Error('ids and modifiers differ');
    }
    if (this.rows.has(`row:layer:${id}`)) throw new Error(`${id} already exists`);
    const copyId = `row:layer:${id}`;
    const copy = clone(src);
    copy.id = copyId;
    copy.path = layerPath(id);
    copy.name = id;
    this.setValue(copy, 'label', `${val(src, 'label')} copy`);
    this.setValue(copy, 'state', 'active');
    const position = (val(src, 'transform2d.position') as [number, number] | undefined) ?? [0, 0];
    const scale = (val(src, 'transform2d.scale') as [number, number] | undefined) ?? [1, 1];
    const rotation = (val(src, 'transform2d.rotation') as number | undefined) ?? 0;
    this.setValue(copy, 'transform2d.position', position);
    this.setValue(copy, 'transform2d.scale', scale);
    this.setValue(copy, 'transform2d.rotation', rotation);
    const copies = mods.map((m, i) => {
      const mc = clone(m);
      mc.name = modifierIds[i];
      mc.id = `row:modifier:${id}:${modifierIds[i]}`;
      mc.path = `${copy.path}/${modifierIds[i]}`;
      mc.parent = copyId;
      if (slotOf(mc, 'mask')) {
        const fresh = maskIds[i];
        if (!fresh) throw new Error(`${m.path}: a masked modifier came with no mask id`);
        // only the mask has a ref to renew: a driver binding is copied as it is
        mc.bindings = mc.bindings?.map((b) =>
          b.on.slot === 'mask' ? { ...b, values: { ...b.values, refId: fresh } } : b,
        );
      }
      return mc;
    });
    if (copies.length > 0) copy.orders = { modifiers: copies.map((m) => m.id) };
    // a generator layer: its generator child is copied under the id the payload gave, and the
    // copy's `generator` reference points at it (Rust refuses a duplicate that comes with none)
    const generatorRef = src.refs?.generator?.node;
    if (generatorRef) {
      if (!generatorId) throw new Error(`${src.path}: a generator layer came with no generatorId`);
      const gc = clone(this.rows.get(generatorRef) as Row);
      gc.name = generatorId;
      gc.id = `row:modifier:${id}:${generatorId}`;
      gc.path = `${copy.path}/${generatorId}`;
      gc.parent = copyId;
      copy.refs = { ...copy.refs, generator: { node: gc.id } };
      this.rows.set(gc.id, gc);
    }
    this.rows.set(copy.id, copy);
    for (const m of copies) this.rows.set(m.id, m);
    stack.splice(stack.indexOf(src.id), 0, copyId);
    this.at('/layers').orders = { stack };
  }

  /** The unlocked vector layer's row at `path`. */
  private vector(path: string): Row {
    const row = this.at(path);
    if (row.parent !== 'row:layers' || row.type !== 'vector') {
      throw new Error(`${path} isn't a vector layer`);
    }
    this.unlocked(row);
    return row;
  }

  /**
   * `text.to_outlines`: a vector layer in the text layer's place in the stack, with its props
   * and transform, its modifier rows moved over (same row ids and names, a new parent and path),
   * and every binding sourced from the text layer pointing at the vector layer.
   */
  private textToOutlines(path: string, id: string, paths: unknown): void {
    const text = this.at(path);
    if (text.parent !== 'row:layers' || text.type !== 'text') {
      throw new Error(`${path} isn't a text layer`);
    }
    this.unlocked(text);
    if (this.rows.has(`row:layer:${id}`)) throw new Error(`${id} already exists`);
    const vector: Row = {
      id: `row:layer:${id}`,
      path: layerPath(id),
      name: id,
      type: 'vector',
      role: 'node',
      parent: 'row:layers',
    };
    for (const key of ['label', 'output', 'visible', 'blendMode', 'opacity']) {
      this.setValue(vector, key, val(text, key));
    }
    for (const key of ['transform2d.position', 'transform2d.scale', 'transform2d.rotation']) {
      if (text.set?.includes(key)) this.setValue(vector, key, val(text, key));
    }
    this.setValue(vector, 'state', 'active');
    this.setValue(vector, 'paths', paths);
    this.setValue(vector, 'fillRule', 'nonzero');
    const order = text.orders?.modifiers ?? [];
    for (const mid of order) {
      const m = this.rows.get(mid) as Row;
      m.parent = vector.id;
      m.path = `${vector.path}/${m.name}`;
    }
    if (order.length > 0) vector.orders = { modifiers: [...order] };
    this.rows.set(vector.id, vector);
    for (const r of this.rows.values()) {
      for (const b of r.bindings ?? []) if (b.source === text.id) b.source = vector.id;
    }
    this.rows.delete(text.id);
    const layers = this.at('/layers');
    layers.orders = {
      stack: (layers.orders?.stack ?? []).map((rid) => (rid === text.id ? vector.id : rid)),
    };
  }

  /** The modifier row at `path` and the layer it belongs to. */
  private modifier(path: string): { row: Row; layer: Row } {
    const row = this.at(path);
    const layer = row.parent ? this.rows.get(row.parent) : undefined;
    if (layer?.parent !== 'row:layers' || !row.type.startsWith('op.')) {
      throw new Error(`${path} isn't a modifier`);
    }
    return { row, layer };
  }

  private unlocked(layer: Row): void {
    if (val(layer, 'state') === 'locked') throw new Error(`${layer.path} is locked`);
  }

  private modifierOrder(layer: Row): string[] {
    return [...(layer.orders?.modifiers ?? [])];
  }

  private setOrder(layer: Row, order: string[]): void {
    if (order.length > 0) layer.orders = { ...layer.orders, modifiers: order };
    else if (layer.orders) {
      const { modifiers: _gone, ...rest } = layer.orders;
      layer.orders = Object.keys(rest).length > 0 ? rest : undefined;
    }
  }

  /** `modifier.add`: last in the order, every param written: the catalogue's default or `own`. */
  private addModifier(path: string, id: string, type: string, own: unknown): void {
    const layer = this.at(path);
    if (layer.parent !== 'row:layers') throw new Error(`${path} isn't a layer`);
    this.unlocked(layer);
    const op = this.catalogue.find((o) => o.name === type);
    if (!op) throw new Error(`no op ${type}`);
    const row: Row = {
      id: `row:modifier:${layer.name}:${id}`,
      path: modifierPath(layer.name, id),
      name: id,
      type: `op.${type}`,
      role: 'node',
      parent: layer.id,
    };
    if (this.rows.has(row.id)) throw new Error(`${id} already exists`);
    this.setValue(row, 'enabled', true);
    for (const p of op.params ?? []) this.setValue(row, `${PARAM_PREFIX}${p.name}`, p.default);
    for (const [name, v] of Object.entries((own ?? {}) as Record<string, unknown>)) {
      if (!(op.params ?? []).some((p) => p.name === name)) throw new Error(`no param ${name}`);
      this.setValue(row, `${PARAM_PREFIX}${name}`, v);
    }
    this.rows.set(row.id, row);
    this.setOrder(layer, [...this.modifierOrder(layer), row.id]);
  }

  /** Whether `consumer`'s layer is reached from `driver`'s pixel-driven masks (`driver_refusal`). */
  private drives(consumer: string, driver: string): boolean {
    const seen = new Set<string>();
    const stack = [driver];
    while (stack.length > 0) {
      const layer = this.rows.get(stack.pop() as string);
      for (const mid of layer?.orders?.modifiers ?? []) {
        for (const b of this.rows.get(mid)?.bindings ?? []) {
          if (this.rows.get(b.source)?.type !== 'pixel') continue;
          if (b.source === consumer) return true;
          if (!seen.has(b.source)) {
            seen.add(b.source);
            stack.push(b.source);
          }
        }
      }
    }
    return false;
  }

  /** A layer's transform as a mask snapshots it: unmoved reads as the identity. */
  private transformOf(layer: Row): unknown {
    const [x, y] = (val(layer, 'transform2d.position') as [number, number] | undefined) ?? [0, 0];
    const [scaleX, scaleY] = (val(layer, 'transform2d.scale') as [number, number] | undefined) ?? [
      1, 1,
    ];
    const rotation = (val(layer, 'transform2d.rotation') as number | undefined) ?? 0;
    return { x, y, scaleX, scaleY, rotation };
  }

  /** The mask slot bound from `source`: it keeps its `refId`, else takes the modifier's id. */
  private bindMask(
    modifier: Row,
    source: Row,
    [featherPx, expand, invert]: [number, number, boolean],
    { space, attach }: { space?: string; attach?: unknown },
  ): void {
    const refId = (slotOf(modifier, 'mask')?.values?.refId as string | undefined) || modifier.name;
    setSlot(modifier, {
      on: { slot: 'mask' },
      source: source.id,
      values: {
        refId,
        featherPx,
        expand,
        invert,
        ...(space ? { space } : {}),
        ...(attach ? { attachTransform: attach } : {}),
      },
    });
  }

  /** The hidden selection layer `mask.from_marquee` and `selection.save` both make, on top. */
  private addSelectionLayer(p: Record<string, unknown>): Row {
    const id = p.vectorId as string;
    if (this.rows.has(`row:layer:${id}`)) throw new Error(`${id} already exists`);
    if (typeof p.label !== 'string' || !Array.isArray(p.paths)) {
      throw new Error('selection: a label and paths are needed');
    }
    if (!['nonzero', 'evenodd'].includes(p.fillRule as string)) {
      throw new Error(`${p.fillRule} isn't a fill rule`);
    }
    const node = {
      id,
      type: 'vector',
      label: p.label,
      state: 'active',
      output: 'image',
      visible: false,
      blendMode: 'normal',
      opacity: 1,
      cameraId: null,
      modifiers: [],
      paths: p.paths,
      fillRule: p.fillRule,
      role: 'selection',
    } as unknown as SceneNode;
    const [vector] = layerRows(node, { maskRefs: {} } as Scene);
    this.rows.set(vector.id, vector);
    const layers = this.at('/layers');
    layers.orders = { stack: [vector.id, ...(layers.orders?.stack ?? [])] };
    return vector;
  }

  /** `mask.from_marquee`: the hidden layer on top, the node-pinned binding, the replace rule. */
  private maskFromMarquee(p: Record<string, unknown>): void {
    const { row, layer } = this.modifier(p.at as string);
    this.unlocked(layer);
    const previous = slotOf(row, 'mask')?.source;
    const vector = this.addSelectionLayer(p);
    this.bindMask(row, vector, [p.featherPx, p.expand, p.invert] as never, {
      space: 'node',
      attach: this.transformOf(layer),
    });
    const old = previous ? this.rows.get(previous) : undefined;
    if (!old || old.id === vector.id || old.id === layer.id) return;
    const used = [...this.rows.values()].some((r) => r.bindings?.some((b) => b.source === old.id));
    const ours =
      val(old, 'role') === 'selection' || String(val(old, 'label')).startsWith('Selection (');
    if (!used && ours) this.removeLayer(old.path);
  }

  /** One commit: the edit, the undo snapshot (one per gesture), and the update. */
  private commit(label: string, edit: () => void): Ran {
    const before = clone(this.rows);
    try {
      edit();
    } catch (e) {
      this.rows = before;
      throw e;
    }
    if (!this.gesture?.saved) this.undos.push(before);
    if (this.gesture) this.gesture.saved = true;
    this.redos = [];
    this.seq += 1;
    const update: Update = {
      seq: this.seq,
      label,
      changes: [],
      rows: clone([...this.rows.values()]),
      removed: [...before.keys()].filter((rid) => !this.rows.has(rid)),
      generation: this.generation,
    };
    for (const f of this.onCommit) f(update);
    this.unsaved = true;
    this.emitStatus();
    return { committed: { seq: this.seq, label } };
  }

  private restore(rows: Map<string, Row> | undefined): void {
    if (!rows) return;
    const removed = [...this.rows.keys()].filter((id) => !rows.has(id));
    this.rows = clone(rows);
    this.seq += 1;
    const update: Update = {
      seq: this.seq,
      label: 'Undo',
      changes: [],
      rows: clone([...this.rows.values()]),
      removed,
      generation: this.generation,
    };
    for (const f of this.onCommit) f(update);
  }
}
