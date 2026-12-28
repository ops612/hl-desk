// The voice model download as Settings and the speak-to-type bar show it. Pure, tested by
// download.test.ts.
export type Progress = { done: number; total: number };

const mb = (bytes: number) => Math.floor(bytes / 1_000_000);

/** 0 to 1. */
export function downloadPart(p: Progress): number {
  return p.total > 0 ? Math.min(1, Math.max(0, p.done / p.total)) : 0;
}

/** "147 of 589 MB"; the file is checked after the last byte, which takes a few seconds. */
export function downloadLine(p: Progress): string {
  return p.done >= p.total ? "Almost ready" : `${mb(p.done)} of ${mb(p.total)} MB`;
}
