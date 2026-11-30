// 接続の case(上流のレコードの union の枝を選ぶ、conditional-dataflow.md §10.3、#701)
import { test } from "node:test";
import assert from "node:assert/strict";
import { connectionLabel } from "../src/diagram/graph.ts";
import { unionRecordNames } from "../src/avro.ts";

test("case のある接続の線のラベルは、名前空間を除いた枝の名前を添える", () => {
  assert.equal(connectionLabel("v"), "v");
  assert.equal(connectionLabel("v", "t.nav.Hold"), "v (case: Hold)");
  assert.equal(connectionLabel("v", "Hold"), "v (case: Hold)");
});

const hold = { type: "record", name: "Hold", namespace: "t.nav", fields: [{ name: "reason", type: "string" }] };
const reloc = { type: "record", name: "t.nav.Relocalize", fields: [{ name: "hint", type: "double" }] };

test("レコードの union の枝の完全名", () => {
  assert.deepEqual(unionRecordNames([reloc, hold]), ["t.nav.Relocalize", "t.nav.Hold"]);
  // null の枝は除く
  assert.deepEqual(unionRecordNames(["null", reloc, hold]), ["t.nav.Relocalize", "t.nav.Hold"]);
});

test("レコードの union でなければ null", () => {
  assert.equal(unionRecordNames(hold), null);
  assert.equal(unionRecordNames(["null", hold]), null);
  assert.equal(unionRecordNames(["long", hold]), null);
  assert.equal(unionRecordNames(undefined), null);
});
