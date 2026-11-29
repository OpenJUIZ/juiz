// 直近の実行が値なしの処理の出力を薄く描く(#646、仕様 conditional-dataflow.md §6)。npm test
import assert from "node:assert/strict";
import { test } from "node:test";
import type { SystemProfile } from "../src/api/types.ts";
import { buildGraph } from "../src/diagram/graph.ts";
import { buildModel } from "../src/model.ts";

const process = (name: string, extra: Record<string, unknown>) => ({
  name,
  type_name: "maybe",
  identifier: `core://core/process/${name}::maybe`,
  arguments: [],
  ...extra,
});

test("profile の last_output_none を図のノードの outputNone にする", () => {
  const profile = {
    name: "sys",
    type_name: "System",
    system_store: { uuid: "u-sys" },
    core_store: {
      processes: [process("none0", { last_output_none: true }), process("value0", {})],
      containers: [],
      container_processes: [],
      ecs: [],
      brokers: [],
    },
    subsystems: [],
    mastersystem: [],
    connections: [],
  } as unknown as SystemProfile;
  const graph = buildGraph(buildModel(profile, "http://localhost:8002").root);
  const byName = new Map(graph.nodes.map((n) => [n.data.name, n.data]));
  assert.equal(byName.get("none0")?.outputNone, true);
  assert.equal(byName.get("value0")?.outputNone, false);
});
