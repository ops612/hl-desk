// Sign PDF: pure helpers for saved items (tested in pixels.test.ts): today's date in the chosen
// format, a chop photo's white paper made see-through, and the box around what is drawn.

/** Date formats offered for "Today's date". */
export const DATE_FORMATS = ["8 Dec 2026", "08/12/2026", "2026-12-08", "2026年12月8日"] as const;
export type DateFormat = (typeof DATE_FORMATS)[number];

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const two = (n: number) => String(n).padStart(2, "0");

/** `d` written in `format` (named by how 8 Dec 2026 looks in it). */
export function formatDate(d: Date, format: DateFormat): string {
  const day = d.getDate();
  const month = d.getMonth() + 1;
  const year = d.getFullYear();
  switch (format) {
    case "08/12/2026":
      return `${two(day)}/${two(month)}/${year}`;
    case "2026-12-08":
      return `${year}-${two(month)}-${two(day)}`;
    case "2026年12月8日":
      return `${year}年${month}月${day}日`;
    default:
      return `${day} ${MONTHS[month - 1]} ${year}`;
  }
}

/**
 * Makes white and near-white pixels see-through (RGBA in place), so a photographed or scanned
 * chop sits on the page without a white box. Light pixels fade out smoothly between `soft` and
 * `hard` (by their lightest-channel value) so the edges of the ink stay clean.
 */
export function clearWhite(rgba: Uint8ClampedArray, soft = 200, hard = 235): void {
  for (let i = 0; i < rgba.length; i += 4) {
    const light = Math.min(rgba[i], rgba[i + 1], rgba[i + 2]);
    if (light >= hard) rgba[i + 3] = 0;
    else if (light > soft) rgba[i + 3] = Math.round((rgba[i + 3] * (hard - light)) / (hard - soft));
  }
}

/** The smallest box holding every pixel that is not see-through, or null when there is none. */
export function contentBox(
  rgba: Uint8ClampedArray,
  width: number,
  height: number,
): { x: number; y: number; w: number; h: number } | null {
  let left = width;
  let top = height;
  let right = -1;
  let bottom = -1;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if (rgba[(y * width + x) * 4 + 3] > 8) {
        if (x < left) left = x;
        if (x > right) right = x;
        if (y < top) top = y;
        if (y > bottom) bottom = y;
      }
    }
  }
  return right < 0 ? null : { x: left, y: top, w: right - left + 1, h: bottom - top + 1 };
}

/** Width and height (points) an item starts at on the page: its longest side `longest` points. */
export function startSize(pxWidth: number, pxHeight: number, longest: number): { w: number; h: number } {
  const scale = longest / Math.max(pxWidth, pxHeight, 1);
  return { w: pxWidth * scale, h: pxHeight * scale };
}
