import assert from "node:assert/strict";
import { test } from "node:test";
import { downloadLine, downloadPart } from "./download.ts";

const total = 589_560_480;

test("the line counts in MB, then says it is nearly there", () => {
  assert.equal(downloadLine({ done: 0, total }), "0 of 589 MB");
  assert.equal(downloadLine({ done: 147_390_120, total }), "147 of 589 MB");
  assert.equal(downloadLine({ done: total - 1, total }), "589 of 589 MB");
  assert.equal(downloadLine({ done: total, total }), "Almost ready");
});

test("the bar stays between empty and full", () => {
  assert.equal(downloadPart({ done: 0, total }), 0);
  assert.equal(downloadPart({ done: total / 2, total }), 0.5);
  assert.equal(downloadPart({ done: total * 2, total }), 1);
  assert.equal(downloadPart({ done: 0, total: 0 }), 0);
});
