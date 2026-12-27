// How Files says errors and sizes, wherever it shows one.

/** An error in the host's own words. */
export const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

export function fmtSize(n: number): string {
  if (n < 1000) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1000;
  let u = 0;
  // The unit is picked by the rounded number: 999,600 bytes is 1.0 MB, never 1000 KB.
  while (Math.round(v) >= 1000 && u < units.length - 1) {
    v /= 1000;
    u += 1;
  }
  return `${v < 9.95 ? v.toFixed(1) : Math.round(v)} ${units[u]}`;
}
