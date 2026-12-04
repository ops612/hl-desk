// Pure helpers for the Compress window (src/compress/main.ts); tested in format.test.ts.

/** "2.4 MB", "380 KB", "900 B". */
export function formatBytes(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)} MB`;
  if (n >= 1_000) return `${Math.round(n / 1_000)} KB`;
  return `${n} B`;
}

/** "-84%" for a copy that is 16% of the original's size. */
export function saved(before: number, after: number): string {
  if (before <= 0) return "";
  return `-${Math.max(0, Math.round((1 - after / before) * 100))}%`;
}

/** The file name of a path with / or \ separators. */
export function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}
