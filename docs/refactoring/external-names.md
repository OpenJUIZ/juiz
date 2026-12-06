# 外から見える名前の改名候補(今回は変えない)

juiz 本体のリファクタリング(issue #742)の Step 0(#743)で集めた一覧です。ここに挙げた名前は conf・pyjuiz・webui・公式サイト・サンプル(4 言語)・外のブローカー(qmp・Zenoh・ROS 2)に響くので、**このリファクタリングでは変えません**。変えるかどうかは別の計画で決めます(計画書 §5)。Rust の API の名前の規則は [CONTRIBUTING.md](../../CONTRIBUTING.md) の「名前の規則」です。

2026-12-06、main 63a9e9c(v0.10.1)時点で、コードを読んで見つけたものです。網羅はしていません。

## 1. 同じものに違う語

| もの | 使われている語 | 場所 |
|---|---|---|
| 実行コンテキスト | `execution_context` / `ec` / `ecs` | HTTP は `/api/execution_context/*`、CLI は `juiz ec`、conf は `ecs`・`plugins.ec_factories`、Rust の API は `ec_*` |
| 詳細を見る | `profile` / `info` | HTTP・ブローカーは `*/profile`、CLI は `juiz process info` などの `info` |
| 消す | `destroy` / `delete` | HTTP・ブローカーは `*/destroy`、CLI は `juiz connection delete`・`juiz transform delete`(`destroy` は別名)と `juiz composite destroy`・`juiz container destroy` が混在 |
| ブローカーの型 | `broker_type` / `broker_type_name` | サブシステムの登録の値(core_broker の `broker_type`)と、識別子・profile の `broker_type_name` |
| Process と ContainerProcess の両方 | `any_process` | HTTP の `/api/any_process/list`・`profile`。「どちらでも」を表す語として分かりにくい |

## 2. 略語・読みにくい語

| 名前 | 場所 | メモ |
|---|---|---|
| `p_apply` | HTTP `/api/process/p_apply`・`/api/container_process/p_apply`、conf の Process の `p_apply` | 部分適用(partial apply)。`call_partial` と並ぶので紛らわしい |
| `call_partial` | HTTP・CLI `call-partial` | `p_apply` との違い(拘束値を書き換えるかどうか)が名前から読めない |
| `openapi_spec` | HTTP `/api/*/openapi_spec` | |
| `filesystem_list` | HTTP `/api/system/filesystem_list` | ブローカー越し(CRUD の層)では `system/profile` に `path` を付けて読んでいて、HTTP の経路と合っていない(ゴールデンテストで固定した今の振る舞い。リファクタリング Step 3 で対応表を作るときに直すか決める) |

## 3. 置き場所の形がそろっていないもの

| 名前 | メモ |
|---|---|
| CLI のサブコマンドの綴り | clap の既定で `container-process`・`call-partial` のようにハイフン、HTTP は `container_process`・`call_partial` のように下線 |
| conf の `option.http_broker` | ほかのブローカーは `brokers` の配列に書くのに、HTTP だけ `option` の下 |

## 4. 進め方の案(決めていない)

- 変えるときは旧名を別名として残し(conf のキーは両方読む、CLI は clap の `alias`、HTTP は両方のパスを受ける)、1 minor の間は警告を出す。
- pyjuiz・webui の `openapi.gen.ts`・サイトの文書・サンプルを同じ版でそろえる。
