// Run: node --test tools/old-colours.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { allowed, findOld, parseAllow, staleAllow } from "./old-colours.mjs";

test("finds an old colour as hex, in any case, with its line", () => {
  assert.deepEqual(findOld("a\ncolor: #8e3b22;"), [{ line: 2, colour: "#8E3B22" }]);
  assert.deepEqual(findOld("#C98E62ff"), [{ line: 1, colour: "#C98E62" }]);
});

test("finds an old colour as rgb() and rgba(), with commas or spaces", () => {
  assert.equal(findOld("rgba(201,142,98,.2) rgb(140 203 234)").length, 2);
  assert.equal(findOld("rgba(201, 142, 98, 0.2)")[0].colour, "#C98E62");
});

test("leaves the new colours, and near misses, alone", () => {
  assert.equal(findOld("#1F4FC4 rgba(1, 142, 98, 1)").length, 0);
  assert.equal(findOld("abc16141A 0x16141A7 #16141A7").length, 0);
});

test("finds an old colour written without a hash, as Plymouth and GRUB settings do", () => {
  assert.deepEqual(findOld("bgcolor=0x16141A"), [{ line: 1, colour: "#16141A" }]);
});

test("every exception has a reason", () => {
  assert.deepEqual(parseAllow("# note\n\na/b.ts: people's documents\nc/: old pictures\n"), ["a/b.ts", "c/"]);
  assert.throws(() => parseAllow("a/b.ts\n"), /a\/b\.ts.*reason/);
});

test("an exception matches its file, or every file in its folder", () => {
  assert.equal(allowed("a/b.ts", ["a/b.ts"]), true);
  assert.equal(allowed("a/b.tsx", ["a/b.ts"]), false);
  assert.equal(allowed("c/d/e.ts", ["c/"]), true);
  assert.equal(allowed("cc/e.ts", ["c/"]), false);
});

test("an exception that matches no file is stale", () => {
  const files = ["a/b.ts", "c/d/e.ts"];
  assert.deepEqual(staleAllow(["a/b.ts", "c/"], files), []);
  assert.deepEqual(staleAllow(["a/gone.ts", "a/b.ts", "x/", "c/d/"], files), ["a/gone.ts", "x/"]);
  // a folder written without its slash is not that folder
  assert.deepEqual(staleAllow(["c/d"], files), ["c/d"]);
});
