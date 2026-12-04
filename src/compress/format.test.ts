import { test } from "node:test";
import assert from "node:assert/strict";
import { baseName, formatBytes, saved } from "./format.ts";

test("formatBytes", () => {
  assert.equal(formatBytes(2_400_000), "2.4 MB");
  assert.equal(formatBytes(380_400), "380 KB");
  assert.equal(formatBytes(900), "900 B");
});

test("saved", () => {
  assert.equal(saved(1000, 160), "-84%");
  assert.equal(saved(0, 10), "");
  assert.equal(saved(100, 120), "-0%");
});

test("baseName", () => {
  assert.equal(baseName(String.raw`C:\Users\a\IMG 1.jpg`), "IMG 1.jpg");
  assert.equal(baseName("/Users/a/b.png"), "b.png");
});
