import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { MAIN, MORE, languageName } from "./languages.ts";

test("the list is the one Rust accepts", () => {
  const rust = readFileSync("src-tauri/src/voice/text.rs", "utf8");
  const codes = [...rust.match(/LANGUAGES: \[&str; \d+\] = \[([\s\S]*?)\];/)![1].matchAll(/"([a-z]+)"/g)].map((m) => m[1]);
  const ours = [...MAIN, ...MORE].map(([c]) => c).filter((c) => c !== "auto");
  assert.deepEqual([...ours].sort(), [...codes].sort());
  assert.equal(new Set(ours).size, ours.length);
});

test("the long list is A to Z", () => {
  const names = MORE.map(([, n]) => n);
  assert.deepEqual(names, [...names].sort());
});

test("names for the bar", () => {
  assert.equal(languageName("yue"), "Cantonese");
  assert.equal(languageName("auto"), "Any language");
});
