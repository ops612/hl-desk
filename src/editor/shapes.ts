// Pure parts of the editor's Arrow and Circle tools (tested in shapes.test.ts): where an arrow's
// head goes, the circle a drag draws, and whether a point is on a shape (to select it).

export type Point = [number, number];
/** An arrow from (x1, y1) to its tip (x2, y2), or a circle drawn inside that box. */
export type ShapeKind = "arrow" | "circle";
export type ShapeBox = { x1: number; y1: number; x2: number; y2: number };

/**
 * The end point of a circle drag: with `round` (Shift held) the box is made square, its side the
 * longer of the two drag lengths, in the direction of the drag.
 */
export function circleEnd(from: Point, to: Point, round: boolean): Point {
  if (!round) return to;
  const dx = to[0] - from[0];
  const dy = to[1] - from[1];
  const side = Math.max(Math.abs(dx), Math.abs(dy));
  return [from[0] + (dx < 0 ? -side : side), from[1] + (dy < 0 ? -side : side)];
}

/** Centre and radii of the circle (an ellipse when the box is not square) inside the box. */
export function ellipse(b: ShapeBox): { cx: number; cy: number; rx: number; ry: number } {
  return {
    cx: (b.x1 + b.x2) / 2,
    cy: (b.y1 + b.y2) / 2,
    rx: Math.abs(b.x2 - b.x1) / 2,
    ry: Math.abs(b.y2 - b.y1) / 2,
  };
}

/**
 * The arrow's parts for a line `width` wide: the shaft from the start to the base of the head
 * (so the tip stays sharp) and the three corners of the head (tip first). The head is 4.5 line
 * widths long, at most half the arrow, and 3.5 line widths wide.
 */
export function arrowParts(b: ShapeBox, width: number): { shaftEnd: Point; head: [Point, Point, Point] } {
  const dx = b.x2 - b.x1;
  const dy = b.y2 - b.y1;
  const length = Math.hypot(dx, dy);
  const tip: Point = [b.x2, b.y2];
  if (length === 0) return { shaftEnd: tip, head: [tip, tip, tip] };
  const ux = dx / length;
  const uy = dy / length;
  const headLength = Math.min(4.5 * width, length / 2);
  const half = Math.min(1.75 * width, headLength * 0.8);
  const base: Point = [b.x2 - ux * headLength, b.y2 - uy * headLength];
  return {
    // The shaft stops a little inside the head so its round cap never pokes past the sides.
    shaftEnd: [b.x2 - ux * headLength * 0.7, b.y2 - uy * headLength * 0.7],
    head: [tip, [base[0] - uy * half, base[1] + ux * half], [base[0] + uy * half, base[1] - ux * half]],
  };
}

/** Distance from point p to the segment a-b. */
export function distanceToSegment(px: number, py: number, a: Point, b: Point): number {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const len = dx * dx + dy * dy;
  const t = len ? Math.max(0, Math.min(1, ((px - a[0]) * dx + (py - a[1]) * dy) / len)) : 0;
  return Math.hypot(px - (a[0] + t * dx), py - (a[1] + t * dy));
}

/** About how far point p is from the circle's outline (exact for a round circle). */
export function distanceToEllipse(px: number, py: number, b: ShapeBox): number {
  const { cx, cy, rx, ry } = ellipse(b);
  // A flat box is a line.
  if (rx < 1 || ry < 1) return distanceToSegment(px, py, [b.x1, b.y1], [b.x2, b.y2]);
  const nx = (px - cx) / rx;
  const ny = (py - cy) / ry;
  const r = Math.hypot(nx, ny);
  if (r === 0) return Math.min(rx, ry);
  // The outline point on the same ray from the centre.
  const ox = cx + (nx / r) * rx;
  const oy = cy + (ny / r) * ry;
  return Math.hypot(px - ox, py - oy);
}

/** True when p is within `reach` of the shape's line (a circle is picked by its outline only). */
export function onShape(kind: ShapeKind, b: ShapeBox, px: number, py: number, reach: number): boolean {
  return kind === "arrow"
    ? distanceToSegment(px, py, [b.x1, b.y1], [b.x2, b.y2]) <= reach
    : distanceToEllipse(px, py, b) <= reach;
}

/** Top-centre of the shape's box (where "Delete to remove" goes). */
export function shapeTop(b: ShapeBox): Point {
  return [(b.x1 + b.x2) / 2, Math.min(b.y1, b.y2)];
}
