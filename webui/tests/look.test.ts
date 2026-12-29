// 見た目と基調の色(src/look.ts)
import assert from "node:assert/strict";
import { test } from "node:test";
import { ACCENTS, LOOKS, LOOK_COLORS, contrast, isColor, readableAccent } from "../src/look.ts";

test("用意した色は、どの見た目の背景でもそのまま読める", () => {
  for (const { key } of LOOKS)
    for (const { color, label } of ACCENTS)
      assert.equal(readableAccent(color, LOOK_COLORS[key].bg), color, `${key} ${label}`);
});

test("暗い色は、読める明るさになるまで明るくする", () => {
  for (const color of ["#000000", "#000080", "#3a0000"]) {
    const fixed = readableAccent(color, "#05070f");
    assert.ok(isColor(fixed));
    assert.ok(contrast(fixed, "#05070f") >= 4.5, `${color} -> ${fixed}`);
  }
});

test("色の形でないものは受け付けない", () => {
  assert.ok(isColor("#A0b1c2"));
  for (const v of ["red", "#fff", "#12345g", "#123456;", null, 3]) assert.ok(!isColor(v));
});
