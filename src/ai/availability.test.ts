import { beforeEach, describe, expect, it, vi } from 'vitest';
import { loadAiAvailability, useAiAvailabilityStore } from './availability';

describe('AI availability', () => {
  beforeEach(() => useAiAvailabilityStore.setState({ available: false }));

  it('is off until the host has answered', () => {
    expect(useAiAvailabilityStore.getState().available).toBe(false);
  });

  it('keeps what the host says: on for a Mac', async () => {
    expect(await loadAiAvailability(async () => true)).toBe(true);
    expect(useAiAvailabilityStore.getState().available).toBe(true);
  });

  it('keeps what the host says: off for Windows', async () => {
    useAiAvailabilityStore.setState({ available: true });
    expect(await loadAiAvailability(async () => false)).toBe(false);
    expect(useAiAvailabilityStore.getState().available).toBe(false);
  });

  it('stays off when the host cannot answer', async () => {
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    expect(
      await loadAiAvailability(async () => {
        throw new Error('no host');
      }),
    ).toBe(false);
    expect(useAiAvailabilityStore.getState().available).toBe(false);
    error.mockRestore();
  });
});
