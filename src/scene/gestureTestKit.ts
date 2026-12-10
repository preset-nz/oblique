/**
 * Test kit for gestures: `gestures.test.ts` and the tests of the components that use them.
 *
 * `harnessReact` and `mount` run a component's hooks in a node test with no DOM. `vi.mock('react',
 * ...)` swaps in these `useRef`, `useEffect` and `useCallback`; `mount` calls a component
 * function once, runs its effects and hands back an `unmount` that runs their cleanups. There is
 * no re-render, and `useCallback` returns its first function.
 *
 * ```ts
 * vi.mock('react', async (importActual) =>
 *   (await import('@/scene/gestureTestKit')).harnessReact(await importActual<typeof import('react')>()),
 * );
 * ```
 *
 * `fakeBackend` stands in for rhizome and counts what the gestures send it.
 */
import type * as ReactNamespace from 'react';
import { expect } from 'vitest';
import { setTransactionBackend } from './transaction';

type Cleanup = undefined | (() => void);

interface Mounting {
  slots: unknown[];
  cursor: number;
  effects: Array<() => Cleanup>;
}

let current: Mounting | null = null;

function slot<T>(make: () => T): T {
  if (!current) throw new Error('hookHarness: a hook ran outside mount()');
  const i = current.cursor++;
  if (!(i in current.slots)) current.slots[i] = make();
  return current.slots[i] as T;
}

const useRef = (initial: unknown) => slot(() => ({ current: initial }));
const useCallback = (fn: unknown) => slot(() => fn);
const useEffect = (effect: () => Cleanup) => {
  const first = !(current && current.cursor in current.slots);
  slot(() => true);
  if (first) current?.effects.push(effect);
};

export function harnessReact(actual: typeof ReactNamespace): typeof ReactNamespace {
  const patched = { ...actual, useRef, useEffect, useCallback };
  return { ...patched, default: patched } as unknown as typeof ReactNamespace;
}

export function mount<T>(render: () => T): { result: T; unmount: () => void } {
  const mounting: Mounting = { slots: [], cursor: 0, effects: [] };
  current = mounting;
  let result: T;
  try {
    result = render();
  } finally {
    current = null;
  }
  const cleanups = mounting.effects.map((effect) => effect());
  return {
    result,
    unmount: () => {
      for (const cleanup of cleanups) if (typeof cleanup === 'function') cleanup();
    },
  };
}

/** Rhizome's rules as the gesture tests need them: a begin closes an unmatched earlier one, an end with nothing open is a no-op (counted as stray). */
export function fakeBackend() {
  const state = { begins: 0, ends: 0, cancels: 0, strayEnds: 0, open: false };
  setTransactionBackend({
    begin: () => {
      if (state.open) state.ends += 1; // closed by the new begin
      state.begins += 1;
      state.open = true;
    },
    end: () => {
      if (state.open) state.ends += 1;
      else state.strayEnds += 1;
      state.open = false;
    },
    cancel: () => {
      state.cancels += 1;
      state.open = false;
    },
  });
  return state;
}

/** Every begin is matched by exactly one end or cancel, and Undo is not left greyed. */
export function expectBalanced(state: ReturnType<typeof fakeBackend>) {
  expect(state.open).toBe(false);
  expect(state.begins).toBe(state.ends + state.cancels);
}
