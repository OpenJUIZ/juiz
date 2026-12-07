# 0.11.0 の Rust API の改名

juiz 本体のリファクタリング(issue #742)の Step 8(#751)で、juiz_core・juiz_sdk の公開 Rust API の名前を [CONTRIBUTING.md](../../CONTRIBUTING.md) の「名前の規則」にそろえました。古い名前は `#[deprecated(since = "0.11.0")]` を付けて 0.11 の間だけ残し、**0.12.0 で消しました**。0.12.0 に上げるときは、下の表の新しい名前に置き換えてください(0.11 で deprecated の警告が出ていたところです)。

C ABI・ワイヤ形式(HTTP などで運ぶ JSON、profile の `__class__` の値を含む)・conf のキー・CLI・pyjuiz は変えていません。

## 識別子の型の置き場所(juiz_sdk)

識別子の型を `juiz_sdk::identifier` の下にまとめました。`juiz_sdk::prelude` と `juiz_sdk::manifests` からの再公開(`manifests::ContainerIdentifier` など)はそのままです。

| 古い置き場所 | 新しい置き場所 |
|---|---|
| `juiz_sdk::process_identifier::ProcessIdentifier` | `juiz_sdk::identifier::ProcessIdentifier` |
| `juiz_sdk::topic_identifier::TopicIdentifier` | `juiz_sdk::identifier::TopicIdentifier` |
| `juiz_sdk::topic_identifier::resolve_topic_name` | `juiz_sdk::identifier::resolve_topic_name` |
| `juiz_sdk::connection_identifier::ConnectionIdentifier` | `juiz_sdk::identifier::ConnectionIdentifier` |
| `juiz_sdk::manifests::ContainerIdentifier`(定義は `manifests` の中) | `juiz_sdk::identifier::ContainerIdentifier`(`manifests` からも再公開) |
| `juiz_sdk::manifests::BrokerIdentifier`・`parse_broker_identifier` | `juiz_sdk::identifier::BrokerIdentifier`・`parse_broker_identifier`(同上) |

0.11 では古いモジュールに型の別名(`pub type`)と関数の包みを置いていました。0.12.0 で古いモジュールごと消しました。

## CoreWorker(juiz_core)

取得は `<もの>(&self, id)`、作る・消すは `create_<もの>` / `destroy_<もの>` にしました(`_from_identifier`・`_from_id`・`_ref` をやめた)。引数と戻り値は変えていません。

| 古い名前 | 新しい名前 |
|---|---|
| `process_from_identifier` | `process` |
| `process_from_typename_and_name` | `process_by_type_and_name` |
| `create_process_ref` / `destroy_process_ref` | `create_process` / `destroy_process` |
| `create_container_process_ref` / `destroy_container_process_ref` | `create_container_process` / `destroy_container_process` |
| `container_process_from_id` | `container_process` |
| `container_process_from_typename_and_name` | `container_process_by_type_and_name` |
| `any_process_from_identifier` | `any_process` |
| `any_process_from_typename_and_name` | `any_process_by_type_and_name` |
| `create_container_ref` / `destroy_container_ref` | `create_container` / `destroy_container` |
| `container_from_identifier` | `container` |
| `container_from_typename_and_name` | `container_by_type_and_name` |
| `create_ec_ref` | `create_ec` |
| `ec_from_id` | `ec` |
| `process_proxy_from_identifier` | `process_proxy` |
| `container_proxy_from_identifier` | `container_proxy` |
| `container_process_proxy_from_identifier` | `container_process_proxy` |
| `any_process_proxy_from_identifier` | `any_process_proxy` |
| `ec_proxy_from_identifier` | `ec_proxy` |
| `get_opt_mut` | `option_mut` |

## System(juiz_core)

`self` を受けて `Self` を返す builder の形は `with_…`、値を返すだけのものは `get_` なしにしました。

| 古い名前 | 新しい名前 |
|---|---|
| `set_working_dir(self, …)` | `with_working_dir` |
| `set_subsystem_check(self, …)` | `with_subsystem_check` |
| `set_naming_probe(self, …)` | `with_naming_probe` |
| `start_http_broker(self, bool)` | `with_http_broker` |
| `add_builtin_broker_factory(self, …)` | `with_builtin_broker_factory` |
| `add_builtin_cabi_broker(self, …)` | `with_builtin_cabi_broker` |
| `add_systemproxy_by_id(self, …)` | `with_broker_proxy` |
| `add_subsystem_by_id(self, …)` | `with_subsystem` |
| `get_working_dir` | `working_dir` |
| `register_broker_factories_wrapper` | `register_broker_factories` |
| `wait_for_singal`(0.0.30 から deprecated) | **削除**。`wait_for_signal` を使う |

`set_spin_callback`・`set_spin_sleeptime` は `&mut self` で状態を変えるので、そのままです。

## 型の名前(juiz_core)

`Holder`・`Wrapper` をやめ、何を足す包みかで名付けました。

| 古い名前 | 新しい名前 | 役割 |
|---|---|---|
| `CRUDBrokerHolder` | `CRUDBrokerRunner` | `CRUDBroker` を tokio のタスクで走らせるサーバー |
| `CRUDBrokerProxyHolder` | `CRUDBrokerProxyAdapter` | `CRUDBrokerProxy`(文字列の要求)を `BrokerProxy`(型付きの呼び出し)に合わせる |
| `BrokerFactoriesWrapper`(公開の名前なし) | `BrokerFactories` | ブローカーの Factory と Proxy の Factory の組 |
| `ProcessFactoryWrapper` ほか 2 つ(内部) | `PluginProcessFactory`・`PluginContainerFactory`・`PluginContainerProcessFactory` | プラグインから読んだ Factory と、作ったものの一覧 |
| `ExecutionContextHolder`・`…HolderFactory`(内部) | `ExecutionContextRunner`・`ExecutionContextRunnerFactory` | EC をスレッドで走らせる |
| `ExecutionContextFunction`(内部のトレイト) | `ExecutionContextControl` | EC の start・stop・state・bind |
| `ExecutionContextCore::get_state` | `ExecutionContextCore::state` | |

内部の型は外から名前で使えないので、古い名前は残していません。profile の `__class__` に出る `ContainerFactoryWrapper` などの文字列はワイヤ形式なので変えていません。

## 変えなかったもの

- `BrokerBrokerProxy`: `ProcessBrokerProxy`・`ContainerBrokerProxy` などと同じ「対象 + `BrokerProxy`」の並びで、対象が Broker なので重なっている。並びを崩さないためそのままにした。
- `JuizObjectCoreHolder`(juiz_sdk): すべての Process・Container・Factory が実装するトレイトで、トレイトの改名は古い名前で実装しているコードを壊す(別名を置けない)。
- `ExecutionContextCore`: EC の実装に共通の状態を持つ構造体で、規則の `Core` の意味に合う。
- juiz_sdk の値の API の `get_`(`CapsuleMap::get_int`・`CapsulePtr::get_option` など): Process の作者のコードとサンプル 4 言語に広く響くので、別に決める。
- `BrokerProxy` の各トレイトのメソッド名(`ec_get_state` など): CRUD の API の名前と対応しているので、外の名前(external-names.md)と一緒に決める。
- プロセス全体の `register_builtin_broker_factory`・`register_builtin_cabi_broker`: 外のブローカー(qmp・Zenoh・ROS 2)の組み込みの手順で案内しているので残す。テストでは System ごとの `with_builtin_*` を使う。
