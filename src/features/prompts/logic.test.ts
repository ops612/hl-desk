import assert from "node:assert/strict";
import { test } from "node:test";
import { addTags, allTags, cleanTag, filterTags, isBlank, rowText, suggest, TAG_MAX, visible, type Prompt } from "./logic.ts";

let id = 0;
const make = (p: Partial<Prompt>): Prompt => ({
  id: ++id, name: "", body: "", tags: [], pinned: false, updatedAt: id, ...p,
});
const reply = make({ name: "Reply to a customer", body: "Write a kind reply", tags: ["email", "客人"], updatedAt: 10 });
const quote = make({ name: "Quotation", body: "Turn these notes into a quote", tags: ["email", "sales"], updatedAt: 30 });
const poster = make({ name: "Poster idea", body: "Give me 5 ideas", tags: ["design"], updatedAt: 20, pinned: true });
const plain = make({ body: "翻譯成繁體中文\nKeep the names in English", updatedAt: 40 });
const all = [reply, quote, poster, plain];

test("cleanTag trims, drops a leading # and joins spaces", () => {
  assert.equal(cleanTag("  #Email   reply "), "Email reply");
  assert.equal(cleanTag("＃客人"), "客人");
  assert.equal(cleanTag(" # "), "");
  assert.equal(Array.from(cleanTag("字".repeat(80))).length, TAG_MAX);
});

test("addTags splits on commas, skips doubles and keeps the spelling already in use", () => {
  assert.deepEqual(addTags(["a"], "Email, sales，A、 ,new", ["email", "Sales"]), ["a", "email", "Sales", "new"]);
  assert.deepEqual(addTags(["a"], "   ", []), ["a"]);
});

test("addTags does not change the list it was given", () => {
  const before = ["a"];
  addTags(before, "b", []);
  assert.deepEqual(before, ["a"]);
});

test("allTags puts the most used first", () => {
  assert.equal(allTags(all)[0], "email");
  assert.deepEqual([...allTags(all)].sort(), ["design", "email", "sales", "客人"].sort());
});

test("filterTags offers only tags that still leave a prompt", () => {
  assert.deepEqual(filterTags(all, ["email"]).sort(), ["email", "sales", "客人"].sort());
  assert.deepEqual(filterTags(all, ["design"]), ["design"]);
  assert.equal(filterTags(all, []).length, 4);
});

test("visible: pinned first, then the newest edit", () => {
  assert.deepEqual(visible(all, "", []), [poster, plain, quote, reply]);
});

test("visible: every chosen tag and every word, in the name, text or tags", () => {
  assert.deepEqual(visible(all, "", ["email"]), [quote, reply]);
  assert.deepEqual(visible(all, "", ["email", "sales"]), [quote]);
  assert.deepEqual(visible(all, "KIND customer", []), [reply]);
  assert.deepEqual(visible(all, "客人", []), [reply]);
  assert.deepEqual(visible(all, "繁體", []), [plain]);
  assert.deepEqual(visible(all, "customer", ["sales"]), []);
});

test("suggest leaves out the prompt's own tags and matches what is typed", () => {
  assert.deepEqual(suggest(["email", "sales", "design"], ["email"], ""), ["sales", "design"]);
  assert.deepEqual(suggest(["email", "sales", "design"], [], "S"), ["sales", "design"]);
  assert.deepEqual(suggest(["email"], [], "zzz"), []);
});

test("rowText: the name, or the first line of the text", () => {
  assert.deepEqual(rowText(reply), { title: "Reply to a customer", preview: "Write a kind reply" });
  assert.deepEqual(rowText(plain), { title: "翻譯成繁體中文", preview: "Keep the names in English" });
  assert.deepEqual(rowText(make({ name: "Only a name" })), { title: "Only a name", preview: "No text yet" });
  assert.deepEqual(rowText(make({ body: "\n\n One line " })), { title: "One line", preview: "" });
});

test("isBlank", () => {
  assert.equal(isBlank({ name: " ", body: "\n" }), true);
  assert.equal(isBlank({ name: "a", body: "" }), false);
});
