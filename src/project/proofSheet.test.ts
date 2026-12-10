import { describe, expect, it } from 'vitest';
import { defaultProofMargin } from './proofSheet';

describe('defaultProofMargin', () => {
  it('is 8% of the short edge, rounded', () => {
    expect(defaultProofMargin(1000, 600)).toBe(48);
    expect(defaultProofMargin(333, 900)).toBe(27);
    // the same four pairs as `default_proof_margin` in crates/oblique-render/tests/proof.rs
    expect(defaultProofMargin(200, 100)).toBe(8);
    expect(defaultProofMargin(1280, 960)).toBe(77);
  });
});
