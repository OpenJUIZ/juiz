// 接続の種類の線と言葉(押込・引込・拘束、#645)
import { test } from "node:test";
import assert from "node:assert/strict";
import { connectionEdgeKind } from "../src/diagram/graph.ts";
import { connectionTypeLabel } from "../src/labels.ts";

test("接続の種類を線の種類にする", () => {
  assert.equal(connectionEdgeKind("Push"), "push");
  assert.equal(connectionEdgeKind("Pull"), "pull");
  assert.equal(connectionEdgeKind("Apply"), "apply");
  // 知らないものは押込として描く
  assert.equal(connectionEdgeKind("Unknown"), "push");
});

test("接続の種類の言葉", () => {
  assert.equal(connectionTypeLabel("Push"), "押込");
  assert.equal(connectionTypeLabel("Pull"), "引込");
  assert.equal(connectionTypeLabel("Apply"), "拘束");
});
