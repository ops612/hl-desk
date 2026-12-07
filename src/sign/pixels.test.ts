// npm test (node --test; Node 22.18+ runs TypeScript directly). Not part of tsc (tsconfig exclude).
import assert from "node:assert/strict";
import { test } from "node:test";
import { DATE_FORMATS, clearWhite, contentBox, formatDate, startSize } from "./pixels.ts";

test("formatDate writes each offered format, named after 8 Dec 2026", () => {
  const d = new Date(2026, 11, 8);
  for (const f of DATE_FORMATS) assert.equal(formatDate(d, f), f);
  assert.equal(formatDate(new Date(2027, 0, 25), "08/12/2026"), "25/01/2027");
  assert.equal(formatDate(new Date(2027, 0, 25), "2026年12月8日"), "2027年1月25日");
});

test("clearWhite drops white paper, keeps red ink and fades the light edge", () => {
  const px = new Uint8ClampedArray([
    255, 255, 255, 255, // paper
    200, 30, 40, 255, // red ink (lightest channel 30)
    240, 240, 240, 255, // near white
    218, 218, 218, 255, // half way between soft (200) and hard (235)
  ]);
  clearWhite(px);
  assert.equal(px[3], 0);
  assert.equal(px[7], 255);
  assert.equal(px[11], 0);
  assert.ok(px[15] > 100 && px[15] < 160);
});

test("contentBox finds the drawn part, or null on an empty picture", () => {
  const w = 4;
  const h = 3;
  const px = new Uint8ClampedArray(w * h * 4);
  assert.equal(contentBox(px, w, h), null);
  px[(1 * w + 1) * 4 + 3] = 255;
  px[(2 * w + 2) * 4 + 3] = 255;
  assert.deepEqual(contentBox(px, w, h), { x: 1, y: 1, w: 2, h: 2 });
});

test("startSize scales the longest side to the given points", () => {
  assert.deepEqual(startSize(400, 100, 160), { w: 160, h: 40 });
  assert.deepEqual(startSize(300, 600, 100), { w: 50, h: 100 });
});
