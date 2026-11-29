// 呼び出しフォームの数の入力欄で NaN・無限大を書ける(#683、datatype.md §4)
import { test } from "node:test";
import assert from "node:assert/strict";
import { parseNumberText } from "../src/numbers.ts";

test("小数の型は数と NaN・Infinity・-Infinity を受ける", () => {
  assert.equal(parseNumberText("1.5", false), 1.5);
  assert.equal(parseNumberText(" -2 ", false), -2);
  assert.equal(parseNumberText("NaN", false), "NaN");
  assert.equal(parseNumberText("Infinity", false), "Infinity");
  assert.equal(parseNumberText("-Infinity", false), "-Infinity");
  assert.equal(parseNumberText("inf", false), undefined);
  assert.equal(parseNumberText("", false), undefined);
  assert.equal(parseNumberText("1e999", false), undefined);
});

test("整数の型は NaN・Infinity を受けない", () => {
  assert.equal(parseNumberText("3", true), 3);
  assert.equal(parseNumberText("1.5", true), undefined);
  assert.equal(parseNumberText("Infinity", true), undefined);
  assert.equal(parseNumberText("NaN", true), undefined);
});
