# 0.12.0 の conf・Profile の型

juiz 本体のリファクタリング(issue #742)の Step 11(#754)で、System の conf と、EC・Transform・Pose 通知・Anchor の manifest / profile を `serde_json::Value` から型にしました。Rust の API(`juiz_core`)だけの変更です。

**ワイヤの JSON・conf のキー・C ABI・CLI の表示・pyjuiz は変えていません。** ブローカー越しの要求と応答はワイヤ形式のゴールデンテスト(`brokers/broker_suite/golden/wire_format/*.json`、HTTP と tcptest)が変わらないことで確かめています。

## 1. System の conf: `SystemConfig`

`juiz_core::SystemConfig`(`juiz_core::prelude` にもある)は conf の一番上の項目の構造体です。

| 項目 | 型 |
|---|---|
| `name`・`namespace` | `Option<String>` |
| `package`・`plugins`・`mastersystem`・`option` | `Option<Value>` |
| `processes`・`containers`・`composites`・`composite_containers`・`connections`・`topics`・`brokers`・`broker_proxies`・`subsystems`・`transforms`・`pose_listeners` | `Vec<Value>` |
| `ecs` | `Vec<ExecutionContextConfig>`(EC の manifest と `bind`) |
| ここに無い項目 | `others`(そのまま残す) |

- `SystemConfig::try_from(&Value)` で読み、`to_value()` で JSON に戻します。配列が空の項目は JSON に書きません(書かないのと意味は同じ)。リポジトリにある conf がすべて往復で変わらないことをテスト(`core::conf_keys::repository_confs_round_trip_through_system_config`)で確かめています。
- `System::from_config(&SystemConfig)` で System を作れます。`System::new(Value)` はそのまま残しています(conf を JSON のまま読む今までの道)。`System::config()` は動いている System の conf を型で返します。
- 一番上の知らないキーは、これまでどおり警告もエラーも出しません。Process の知らないキーの警告(#401)も、これまでどおり読み込むところで出します。
- conf の `ecs` の読み込み(system_builder)は `ExecutionContextConfig` を使うようにしました。`name` が無いとエラーになるのは今までと同じです。

## 2. EC の API

`juiz_core::ecs`(`juiz_core::prelude` にもある)に型を足しました。

| 型 | 中身 |
|---|---|
| `ExecutionContextManifest` | `type_name`・`name`(省くと `<type_name>0`)と、EC の種類ごとの項目 `extra`(TimerEC の `rate` など) |
| `ExecutionContextProfile` | `identifier`・`type_name`・`name`・`class_name`・`broker_type_name`・`broker_name`・`namespace`・`auto_start`・`state`・`targets`(`ProcessIdentifier` の配列)と `extra` |
| `ExecutionContextState` | `STARTED`・`STOPPED`・`UNKNOWN`。JSON では文字列(今までと同じ)。0.11 までの `juiz_core::ecs::execution_context_core::ExecutionContextState` と同じもの(そこからも使える) |

`ExecutionContextBrokerProxy` の変更:

| 0.11 | 0.12.0 |
|---|---|
| `ec_create(&Value) -> Value` | `ec_create(&ExecutionContextManifest) -> ExecutionContextProfile` |
| `ec_destroy(id) -> Value` | `ec_destroy(id) -> ExecutionContextProfile` |
| `ec_list(recursive) -> Value` | `ec_list(recursive) -> Vec<Identifier>` |
| `ec_profile(id) -> Value` | `ec_profile(id) -> ExecutionContextProfile` |
| `ec_get_state(id) -> Value` | `ec_get_state(id) -> ExecutionContextState` |
| `ec_start(id) -> Value`・`ec_stop(id) -> Value` | `-> ()`(ワイヤの応答は今までどおり `{}`) |

`CoreWorker::create_ec` も `&ExecutionContextManifest` を受け取ります(0.11 の deprecated の `create_ec_ref` は 0.12.0 で消しました)。

## 3. Transformations の API

`juiz_core::transformations::api_types` に型を足しました。

| 型 | 使う API |
|---|---|
| `TransformProfile`(`identifier`・`source`・`destination`・`transform`・`stamp`・`writers`・`remote`) | `transform_profile`・`transform_create`・`transform_update`・`transform_destroy`(`*_from_system` も) |
| `PoseListenerProfile`(`identifier`・`container`・`process`・`arg`・`reference`・`on_update`・`initial`) | `pose_listener_profile`・`pose_listener_create`・`pose_listener_destroy` |
| `AnchorUpdated`(`identifier`・`stamp`) | `anchor_update` |
| `TransformTreeNode`(`identifier`・`pose`・`transform`・`children`) | `transformations_tree` |

`Transformations`(登録所)の同じ名前の関数と `CoreWorker::create_pose_listener` も同じ型を返します。`writers` が空のとき・`remote` が無いときは、今までどおり JSON に出しません。

## 4. 移行

- JSON で中を見ていたところは、型の項目を読むか、`serde_json::to_value(...)`・`Value::try_from(...)` で今までと同じ JSON にできます。各型に `TryFrom<Value>` と `TryFrom<&型> for Value` があります。
- EC を作るとき: `ec_create(&jvalue!({"type_name": "TimerEC", "name": "t0", "rate": 10.0}))` は `ec_create(&ExecutionContextManifest::new("TimerEC").name("t0").with("rate", 10.0))`、または `ec_create(&jvalue!({...}).try_into()?)`。
- 外のリポジトリ(juiz_qmp_broker など)で直す必要があるのは、これらの API を Rust から直接呼んでいるところだけです。ブローカーの C ABI とワイヤは変わらないので、ブローカーのプラグインを作り直す必要はありません。

## 5. 今回は型にしなかったもの

- `system_profile` の応答(`core_store` の下にすべての種類の profile と、テストのバイナリごとに変わるブローカーの Factory の一覧を持つ)と、`system_add_subsystem` などが受け取るサブシステムの profile。形が大きく、管理画面・pyjuiz がそのまま読んでいるので、型にするなら別の issue にする。
- `container_pose_state` の応答(`PoseStateResponse` の形の `Value`)、Container の 3D モデルの API。
- EC のプラグインが実装する `ExecutionContext::profile()`(プラグインの種類ごとの項目なので `Value` のまま。ホストが `ExecutionContextProfile` の `extra` に入れる)。
