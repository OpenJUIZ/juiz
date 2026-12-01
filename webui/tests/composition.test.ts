// Composite の match の表示(#721、仕様 composition.md §8.3)
import { test } from "node:test";
import assert from "node:assert/strict";
import { caseHead, matchItems, matchOf } from "../src/composition.ts";
import type { CompositeMatch } from "../src/api/types.ts";

const patrol: CompositeMatch = {
  on: { process: "decide_action", args: {} },
  cases: [
    { case: "examples.navigation.Relocalize", as: "r", then: { process: "relocalize", args: { r: { ref: "r" } } } },
    { case: "examples.navigation.Hold", then: { const: null } },
  ],
};

test("case の頭は名前空間を除いた名前と as", () => {
  assert.equal(caseHead({ case: "examples.navigation.Relocalize", as: "r", then: { ref: "r" } }), "case Relocalize as r");
  assert.equal(caseHead({ case: "Hold", then: { const: null } }), "case Hold");
  assert.equal(caseHead({ case: null, then: { const: 0 } }), "case null");
});

test("match の行は on・case(書いた順)・default の順で、case の説明は完全名", () => {
  const items = matchItems({ ...patrol, default: { const: 0 } });
  assert.deepEqual(
    items.map((i) => [i.head, i.title]),
    [
      ["on", undefined],
      ["case Relocalize as r", "examples.navigation.Relocalize"],
      ["case Hold", "examples.navigation.Hold"],
      ["default", undefined],
    ],
  );
  assert.deepEqual(items[0]!.value, patrol.on);
  // default を書かなければ行も無い
  assert.equal(matchItems(patrol).length, 3);
});

test("根や引数の値が match かどうか", () => {
  assert.equal(matchOf({ match: patrol }), patrol);
  assert.equal(matchOf({ process: "add", args: {} }), undefined);
  assert.equal(matchOf({ ref: "r" }), undefined);
});
