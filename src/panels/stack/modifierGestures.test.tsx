import { getFieldRenderer } from '@preset.nz/facets';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react', async (importActual) =>
  (await import('@/scene/gestureTestKit')).harnessReact(
    await importActual<typeof import('react')>(),
  ),
);

import { CHANGE_GESTURE_IDLE_MS } from '@/scene/gestures';
import { expectBalanced, fakeBackend, mount } from '@/scene/gestureTestKit';
import { setTransactionBackend } from '@/scene/transaction';
import { registerModifierFieldRenderers } from './modifierFieldRenderers';

type Props = Record<string, unknown> & { children?: unknown };
type Component = (props: Props) => unknown;
type El = { type?: unknown; props: Props };

function find(node: unknown, match: (el: El) => boolean): El | undefined {
  if (Array.isArray(node)) {
    for (const child of node) {
      const found = find(child, match);
      if (found) return found;
    }
    return undefined;
  }
  if (typeof node !== 'object' || node === null) return undefined;
  const el = node as El;
  if (el.props && match(el)) return el;
  return find(el.props.children, match);
}

/** Renders a registered field renderer the way the panel does (a plain call), then its component's hooks. */
function mountField(
  kind: string,
  field: Record<string, unknown>,
  value: unknown,
  onChange = vi.fn(),
) {
  const renderer = getFieldRenderer(kind) as unknown as (props: Props) => El;
  const element = renderer({ field, value, disabled: false, onChange });
  return mount(() => (element.type as Component)(element.props as Props));
}

const fire = (type: string) => window.dispatchEvent(new Event(type));

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal('window', new EventTarget());
  registerModifierFieldRenderers();
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  setTransactionBackend(null);
});

describe('modifier slider (native range)', () => {
  const field = { kind: 'slider', id: 'amount', path: 'amount', min: 0, max: 1, step: 0.01 };
  const range = (tree: unknown) => find(tree, (el) => el.props.type === 'range') as El;
  const press = (tree: unknown, button = 0) =>
    (range(tree).props.onPointerDown as (e: unknown) => void)({ button });

  it('a pointerdown then a pointerup elsewhere in the window ends the gesture', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountField('slider', field, 0.5);
    press(result);
    expect(backend.open).toBe(true);
    fire('pointerup');
    unmount();
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });

  it('pointercancel ends it', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountField('slider', field, 0.5);
    press(result);
    fire('pointercancel');
    expect(backend.open).toBe(false);
    unmount();
    expectBalanced(backend);
  });

  it('unmounting mid-drag ends it', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountField('slider', field, 0.5);
    press(result);
    unmount();
    expectBalanced(backend);
  });

  it('a secondary button opens nothing', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountField('slider', field, 0.5);
    press(result, 2);
    unmount();
    expect(backend.begins).toBe(0);
  });
});

describe('modifier colour input', () => {
  const field = { kind: 'color', id: 'tint', path: 'tint' };
  const input = (tree: unknown) => find(tree, (el) => el.props.type === 'color') as El;
  const pick = (tree: unknown, hex: string) =>
    (input(tree).props.onChange as (e: unknown) => void)({ target: { value: hex } });

  it('has no focus handler: focusing opens nothing, and a blur with no change ends nothing', () => {
    const backend = fakeBackend();
    const { result, unmount } = mountField('color', field, '#000000');
    expect(input(result).props.onFocus).toBeUndefined();
    (input(result).props.onBlur as () => void)();
    unmount();
    expect(backend).toMatchObject({ begins: 0, ends: 0, strayEnds: 0 });
  });

  it('a change opens one gesture and writes the value; changes within 600 ms stay in it', () => {
    const backend = fakeBackend();
    const onChange = vi.fn();
    const { result, unmount } = mountField('color', field, '#000000', onChange);
    pick(result, '#111111');
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS - 1);
    pick(result, '#222222');
    expect(onChange.mock.calls).toEqual([['#111111'], ['#222222']]);
    expect(backend).toMatchObject({ begins: 1, ends: 0, open: true });
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS);
    expect(backend).toMatchObject({ begins: 1, ends: 1, open: false });
    unmount();
    expectBalanced(backend);
  });

  it('ends on blur and on unmount while open', () => {
    const backend = fakeBackend();
    const first = mountField('color', field, '#000000');
    pick(first.result, '#111111');
    (input(first.result).props.onBlur as () => void)();
    expect(backend.open).toBe(false);
    first.unmount();

    const second = mountField('color', field, '#000000');
    pick(second.result, '#222222');
    expect(backend.open).toBe(true);
    second.unmount();
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });
});
