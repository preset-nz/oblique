import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react', async (importActual) =>
  (await import('./gestureTestKit')).harnessReact(await importActual<typeof import('react')>()),
);

import {
  beginPointerGesture,
  CHANGE_GESTURE_IDLE_MS,
  createChangeGesture,
  useChangeGesture,
  usePointerGesture,
} from './gestures';
import { expectBalanced, fakeBackend, mount } from './gestureTestKit';
import {
  beginGesture,
  beginTransaction,
  endTransaction,
  setTransactionBackend,
} from './transaction';

const fire = (type: string) => window.dispatchEvent(new Event(type));

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal('window', new EventTarget());
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  setTransactionBackend(null);
});

describe('beginGesture', () => {
  it('ends its step once', () => {
    const backend = fakeBackend();
    const end = beginGesture();
    end();
    end();
    expect(backend).toMatchObject({ begins: 1, ends: 1, strayEnds: 0 });
  });

  it('does not close a step that began after it', () => {
    const backend = fakeBackend();
    const endFirst = beginGesture();
    beginTransaction(); // closes the first in the backend
    endFirst();
    expect(backend.open).toBe(true);
    endTransaction();
    expect(backend.strayEnds).toBe(0);
    expectBalanced(backend);
  });
});

describe('change gesture (colour inputs)', () => {
  it('opens nothing for a focus and blur with no change', () => {
    const backend = fakeBackend();
    const { result, unmount } = mount(() => useChangeGesture());
    // the input's onFocus does nothing; its onBlur calls end
    result.end();
    unmount();
    expect(backend).toMatchObject({ begins: 0, ends: 0, strayEnds: 0 });
  });

  it('opens one gesture on the first change, and changes within the idle time stay in it', () => {
    const backend = fakeBackend();
    const writes: string[] = [];
    const { result, unmount } = mount(() => useChangeGesture());
    result.change(() => writes.push('#111111'));
    expect(backend.begins).toBe(1);
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS - 1);
    result.change(() => writes.push('#222222'));
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS - 1);
    result.change(() => writes.push('#333333'));
    expect(writes).toHaveLength(3);
    expect(backend).toMatchObject({ begins: 1, ends: 0, open: true });
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS);
    expect(backend).toMatchObject({ begins: 1, ends: 1, open: false });
    unmount();
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });

  it('writes inside the gesture: the begin comes first', () => {
    const order: string[] = [];
    setTransactionBackend({
      begin: () => void order.push('begin'),
      end: () => void order.push('end'),
      cancel: () => void order.push('cancel'),
    });
    const gesture = createChangeGesture();
    gesture.change(() => order.push('write'));
    gesture.end();
    expect(order).toEqual(['begin', 'write', 'end']);
  });

  it('ends on blur, and the idle timer then does nothing', () => {
    const backend = fakeBackend();
    const { result, unmount } = mount(() => useChangeGesture());
    result.change(() => {});
    result.end();
    expect(backend).toMatchObject({ begins: 1, ends: 1 });
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS * 2);
    unmount();
    expect(backend).toMatchObject({ begins: 1, ends: 1, strayEnds: 0 });
  });

  it('ends on unmount while open (the canvas swallowed the blur, or the layer was deselected)', () => {
    const backend = fakeBackend();
    const { result, unmount } = mount(() => useChangeGesture());
    result.change(() => {});
    expect(backend.open).toBe(true);
    unmount();
    expectBalanced(backend);
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS * 2);
    expect(backend.strayEnds).toBe(0);
  });

  it('a later gesture is not closed by an earlier idle timer', () => {
    const backend = fakeBackend();
    const colour = createChangeGesture();
    colour.change(() => {});
    vi.advanceTimersByTime(300);
    const endSlider = beginGesture(); // another control starts, closing the colour step
    vi.advanceTimersByTime(CHANGE_GESTURE_IDLE_MS);
    expect(backend.open).toBe(true);
    endSlider();
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });
});

describe('pointer gesture (native slider, opacity slider)', () => {
  it('ends on a pointerup anywhere in the window', () => {
    const backend = fakeBackend();
    const { result, unmount } = mount(() => usePointerGesture());
    result();
    expect(backend.open).toBe(true);
    fire('pointerup'); // the release was outside the element
    expect(backend.open).toBe(false);
    unmount();
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });

  it('ends on pointercancel', () => {
    const backend = fakeBackend();
    const { result, unmount } = mount(() => usePointerGesture());
    result();
    fire('pointercancel');
    expect(backend.open).toBe(false);
    unmount();
    expectBalanced(backend);
  });

  it('ends on unmount mid-drag, and takes its listeners off', () => {
    const backend = fakeBackend();
    const { result, unmount } = mount(() => usePointerGesture());
    result();
    unmount();
    expect(backend.open).toBe(false);
    fire('pointerup');
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });

  it('a press that changes nothing still ends on release', () => {
    const backend = fakeBackend();
    const { result } = mount(() => usePointerGesture());
    result(); // no onChange ever fires
    fire('pointerup');
    expectBalanced(backend);
  });

  it('closes an earlier gesture still open when a new one begins', () => {
    const backend = fakeBackend();
    const { result, unmount } = mount(() => usePointerGesture());
    result();
    result();
    fire('pointerup');
    unmount();
    expect(backend.begins).toBe(2);
    expectBalanced(backend);
    expect(backend.strayEnds).toBe(0);
  });

  it('runs onEnd once, however it ends', () => {
    fakeBackend();
    const onEnd = vi.fn();
    const end = beginPointerGesture(onEnd);
    fire('pointerup');
    fire('pointercancel');
    end();
    expect(onEnd).toHaveBeenCalledTimes(1);
  });
});
