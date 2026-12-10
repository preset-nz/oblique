/**
 * Proof-sheet options (features/12-print-toolkit/registration-marks-and-colour-bars.md).
 *
 * The layout and the painter are Rust's now (Epic 29 story 7b, `crates/oblique-render/src/proof.rs`,
 * a line-for-line port of what was here): Export Proof… sends these options to the export in
 * `src-tauri/src/export.rs`. What stays is the option types and the one number the dialog shows
 * before anything is exported, the default margin, which has the same arithmetic as Rust's
 * `default_proof_margin` (a test in each language holds the same size and margin pairs).
 */

export type ProofPaper = 'white' | 'transparent';
export type ProofBarEdge = 'bottom' | 'right';
export type ProofBarSteps = 3 | 5 | 7;

export interface ProofOptions {
  /** Margin in px added on every side. */
  margin: number;
  paper: ProofPaper;
  marks: boolean;
  /** Extra registration marks at the four edge centres (corners are always marked when `marks`). */
  edgeMarks: boolean;
  bars: boolean;
  steps: ProofBarSteps;
  barEdge: ProofBarEdge;
}

/** Default margin: 8 % of the document's short edge, rounded. */
export function defaultProofMargin(docW: number, docH: number): number {
  return Math.round(Math.min(docW, docH) * 0.08);
}
