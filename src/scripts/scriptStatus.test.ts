import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { COOKING_DELAY_MS, type ScriptStatus, useScriptStatusStore } from './scriptStatus';

const status = (running: boolean, layerId = 'a'): ScriptStatus => ({
  layerId,
  warnings: 0,
  log: [],
  running,
});

const cooking = (id = 'a') => useScriptStatusStore.getState().cooking[id] === true;
const say = (s: ScriptStatus) => useScriptStatusStore.getState().set(s);

beforeEach(() => {
  vi.useFakeTimers();
  say(status(false));
  say(status(false, 'b'));
});

afterEach(() => {
  vi.useRealTimers();
});

describe('a script layer shows as cooking only after 300 ms', () => {
  it('is not cooking while the run is younger than the delay', () => {
    say(status(true));
    vi.advanceTimersByTime(COOKING_DELAY_MS - 1);
    expect(cooking()).toBe(false);
  });

  it('is cooking once the run has gone on for the delay, and stops when it answers', () => {
    say(status(true));
    vi.advanceTimersByTime(COOKING_DELAY_MS);
    expect(cooking()).toBe(true);
    say(status(false));
    expect(cooking()).toBe(false);
  });

  it('never shows a run that answers inside the delay', () => {
    say(status(true));
    vi.advanceTimersByTime(100);
    say(status(false));
    vi.advanceTimersByTime(COOKING_DELAY_MS * 2);
    expect(cooking()).toBe(false);
  });

  it('counts from when the run began, not from the last status that said it was running', () => {
    say(status(true));
    vi.advanceTimersByTime(200);
    say(status(true)); // a describe lands mid-run
    vi.advanceTimersByTime(100);
    expect(cooking()).toBe(true);
  });

  it('keeps layers apart', () => {
    say(status(true));
    say(status(true, 'b'));
    vi.advanceTimersByTime(200);
    say(status(false, 'b'));
    vi.advanceTimersByTime(100);
    expect(cooking('a')).toBe(true);
    expect(cooking('b')).toBe(false);
  });

  it('starts the wait again for a second run', () => {
    say(status(true));
    vi.advanceTimersByTime(COOKING_DELAY_MS);
    say(status(false));
    say(status(true));
    vi.advanceTimersByTime(COOKING_DELAY_MS - 1);
    expect(cooking()).toBe(false);
    vi.advanceTimersByTime(1);
    expect(cooking()).toBe(true);
  });
});
