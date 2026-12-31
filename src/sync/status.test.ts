import assert from "node:assert/strict";
import { test } from "node:test";
import { ago, computerText, helpers, noticeText, spaced, stateText, type Computer, type SyncStatus } from "./status.ts";

const NOW = 1_800_000_000_000;
const computer = (c: Partial<Computer>): Computer => ({ id: "x", name: "Mac", this: false, seen: NOW, online: false, signedOut: false, ...c });
const status = (s: Partial<SyncStatus>): SyncStatus => ({
  phase: "on", email: "", number: "", helper: "", computers: [], kinds: { clip: true, note: true, prompt: true }, asking: null, notice: null,
  upToDate: false, syncedAt: 0, signInAgain: false, tooLong: 0, noRoom: 0, ...s,
});

test("ago", () => {
  const at = (min: number) => ago(NOW - min * 60_000, NOW);
  assert.deepEqual([at(0), at(1), at(59), at(60), at(47 * 60), at(48 * 60), at(-5)], ["just now", "1 minute ago", "59 minutes ago", "1 hour ago", "47 hours ago", "2 days ago", "just now"]);
});

test("stateText: a problem before anything else, a short cut is no problem", () => {
  assert.equal(stateText(status({ signInAgain: true, upToDate: true })).text, "Sign in again");
  assert.deepEqual(stateText(status({ upToDate: true })), { text: "Up to date", bad: false });
  assert.equal(stateText(status({ syncedAt: NOW - 60_000 }), NOW).bad, false);
  assert.deepEqual(stateText(status({ syncedAt: NOW - 3 * 3_600_000 }), NOW), { text: "Last synced 3 hours ago", bad: true });
  assert.equal(stateText(status({})).text, "Not synced yet");
  assert.equal(stateText(status({ noRoom: 1, upToDate: true })).text, "Your sync space is full");
  assert.equal(stateText(status({ tooLong: 2, upToDate: true })).text, "2 too long to sync");
});

test("computerText", () => {
  assert.equal(computerText(computer({ this: true, online: true }), NOW), "This computer");
  assert.equal(computerText(computer({ signedOut: true, online: true }), NOW), "Signed out");
  assert.equal(computerText(computer({ online: true }), NOW), "Online");
  assert.equal(computerText(computer({ seen: NOW - 120_000 }), NOW), "Last seen 2 minutes ago");
});

test("helpers leaves out this computer and signed-out ones", () => {
  assert.equal(helpers(status({ computers: [computer({ name: "A" }), computer({ name: "B" }), computer({ name: "C", this: true }), computer({ name: "D", signedOut: true })] })), "A or B");
  assert.equal(helpers(status({})), "your other computer");
});

test("every notice Rust can send has its own words", async () => {
  const { readFileSync } = await import("node:fs");
  const driver = readFileSync(new URL("../../sync-core/src/driver.rs", import.meta.url), "utf8");
  const codes = new Set([...driver.matchAll(/notice\("([a-z-]+)"/g)].map((m) => m[1]));
  for (const c of ["removed", "signed-out", "too-many-computers", "sign-in-failed", "sign-in-stopped"]) codes.add(c);
  const other = noticeText({ code: "?", name: "" }).text;
  assert.ok(codes.size > 10);
  for (const c of codes) if (c !== "failed") assert.notEqual(noticeText({ code: c, name: "Mac" }).text, other, c);
});

test("spaced", () => {
  assert.equal(spaced("482913"), "482 913");
  assert.equal(spaced(""), "");
});
