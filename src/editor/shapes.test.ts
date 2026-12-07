// npm test (node --test; Node 22.18+ runs TypeScript directly). Not part of tsc (tsconfig exclude).
import assert from "node:assert/strict";
import { test } from "node:test";
import { arrowParts, circleEnd, distanceToEllipse, ellipse, onShape, shapeTop } from "./shapes.ts";

const near = (a: number, b: number) => assert.ok(Math.abs(a - b) < 1e-9, `${a} is not ${b}`);

test("circleEnd keeps the drag point unless Shift makes it round", () => {
  assert.deepEqual(circleEnd([10, 10], [50, 30], false), [50, 30]);
  assert.deepEqual(circleEnd([10, 10], [50, 30], true), [50, 50]);
  // Dragging up and left keeps the direction.
  assert.deepEqual(circleEnd([100, 100], [90, 40], true), [40, 40]);
  assert.deepEqual(circleEnd([100, 100], [130, 70], true), [130, 70]);
});

test("ellipse sits inside the box whichever way it was dragged", () => {
  assert.deepEqual(ellipse({ x1: 0, y1: 0, x2: 40, y2: 20 }), { cx: 20, cy: 10, rx: 20, ry: 10 });
  assert.deepEqual(ellipse({ x1: 40, y1: 20, x2: 0, y2: 0 }), { cx: 20, cy: 10, rx: 20, ry: 10 });
});

test("arrowParts puts the tip at the end and the head across the line", () => {
  const { head, shaftEnd } = arrowParts({ x1: 0, y1: 0, x2: 100, y2: 0 }, 4);
  assert.deepEqual(head[0], [100, 0]);
  // Head 18 long (4.5 x 4), 7 each side (1.75 x 4).
  near(head[1][0], 82);
  near(head[1][1], 7);
  near(head[2][0], 82);
  near(head[2][1], -7);
  // The shaft ends inside the head, before the tip.
  assert.ok(shaftEnd[0] > 82 && shaftEnd[0] < 100);
  near(shaftEnd[1], 0);
});

test("a short arrow's head is at most half its length", () => {
  const { head } = arrowParts({ x1: 0, y1: 0, x2: 0, y2: 10 }, 4);
  near(head[1][1], 5);
  near(head[2][1], 5);
});

test("a zero-length arrow does not divide by zero", () => {
  const { head, shaftEnd } = arrowParts({ x1: 5, y1: 5, x2: 5, y2: 5 }, 4);
  assert.deepEqual(shaftEnd, [5, 5]);
  assert.deepEqual(head, [[5, 5], [5, 5], [5, 5]]);
});

test("distanceToEllipse is the distance to a round circle's outline", () => {
  const box = { x1: 0, y1: 0, x2: 100, y2: 100 }; // centre 50,50, radius 50
  near(distanceToEllipse(50, 0, box), 0);
  near(distanceToEllipse(50, 50 - 40, box), 10); // inside, 10 from the line
  near(distanceToEllipse(50, 120, box), 20); // outside
  near(distanceToEllipse(50, 50, box), 50); // centre
});

test("a flat circle box is picked like a line", () => {
  near(distanceToEllipse(50, 3, { x1: 0, y1: 0, x2: 100, y2: 0 }), 3);
});

test("onShape picks an arrow along its line and a circle by its outline", () => {
  assert.ok(onShape("arrow", { x1: 0, y1: 0, x2: 100, y2: 100 }, 50, 52, 3));
  assert.ok(!onShape("arrow", { x1: 0, y1: 0, x2: 100, y2: 100 }, 50, 60, 3));
  const circle = { x1: 0, y1: 0, x2: 100, y2: 100 };
  assert.ok(onShape("circle", circle, 99, 50, 3));
  assert.ok(!onShape("circle", circle, 50, 50, 3)); // the middle is free to click through
});

test("shapeTop is the top centre of the box", () => {
  assert.deepEqual(shapeTop({ x1: 10, y1: 80, x2: 50, y2: 20 }), [30, 20]);
});
