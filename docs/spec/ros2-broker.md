# ROS 2 ブローカー仕様

- 状態: 確定(ROS 2 ブローカー Step 0、issue #665、2026-11-29)
- 親 issue: #664。計画と経緯はプロジェクトの計画書 ros2-bridge-plan.md(§13 が確定版、§9〜§12 が型の扱い)にある
- 関連: ブローカーの C ABI と、この文書で足した Topic の口 [broker-plugin-abi.md](broker-plugin-abi.md) §16、データ型・指紋・互換規則と ROS 2 の型の取り込み [datatype.md](datatype.md) §4〜§7・§10・§25、Topic の共有メモリと `topics:` [large-data.md](large-data.md) §6、似た作りの [zenoh-broker.md](zenoh-broker.md)
- この文書は Step 1〜10(#666〜#674、site#131)の実装の基準になる。実装で仕様を変えるときは、同じ PR でこの文書を直す
- 「しなければならない」「エラーにする」は必須の規則、「してよい」は任意を表す

## 1. 目的と範囲

conf にブローカーを 1 つ足すだけで、今ある juiz のアプリの Topic を ROS 2 の topic として見せ(`ros2 topic echo` できる)、ROS 2 の topic を juiz の Topic として取り込めるようにする。アプリのコードは変えない。

ブローカーの種類名は `ros2`、実装は別リポジトリ [OpenJUIZ/juiz_ros2_broker](https://github.com/OpenJUIZ/juiz_ros2_broker) の C ABI のブローカー(broker-plugin-abi.md)で、`juiz broker install ros2` で入れる。DDS は [rustorb-dds](https://github.com/rustorb/rustorb-dds)(純 Rust、MIT OR Apache-2.0)を使う。ROS 2 を入れずにビルド・実行でき、ROS 2 側は既定の rmw(Fast DDS・Cyclone DDS)のままでよい。

ブローカーは 2 つの役目を持つ。

| 役目 | 中身 | ROS 2 から |
|---|---|---|
| juiz 同士の通り道(§4) | 今の ABI のまま、CRUD のフレームを DDS-RPC で運ぶ。Zenoh ブローカーと同じ形 | 見えない |
| ROS 2 の Topic の層(§5〜§9) | broker-plugin-abi.md §16 で足した Topic の口で、juiz の Topic を ROS 2 の topic として書き、ROS 2 の topic を juiz の Topic に届ける | 見える |
| ROS 2 の service の層(§17) | broker-plugin-abi.md §17 で足した Process の口で、ROS 2 の service を juiz の Process として呼び、juiz の Process を ROS 2 の service として出す | 見える |

| 用語 | 意味 |
|---|---|
| ROS 名 | ROS 2 の topic の名前(`/robot1/cmd_vel`)。DDS の topic 名はその頭に `rt` を付けたもの(`rt/robot1/cmd_vel`) |
| ROS の型 | ROS 2 のメッセージの型(`geometry_msgs/msg/Twist`)。DDS の型名は `geometry_msgs::msg::dds_::Twist_` |
| juiz の型 | datatype.md の型。manifest の `schema`(型参照、datatype.md §6) |
| 出す / 取り込む | juiz の Topic を ROS 2 の topic として書く(juiz → ROS)/ ROS 2 の topic を受けて juiz の Topic に届ける(ROS → juiz) |
| ROS 2 層 | rustorb-dds の上に置く、ROS 2 の名前・型ハッシュ・ノードの告知などの共通部分(§13 で rustorb-dds 側に頼む) |
| 対応表 | juiz の型と ROS の型の対応と、フィールド名の付け替えを書いた YAML(§7.4) |
| インスタンス | juiz 同士の通り道で、1 つの DDS ドメインの中の 1 つのブローカーのサーバーを指す名前(§3) |

## 2. 基本方針

1. **境界は juiz の型だけ。** ABI の Topic の口(broker-plugin-abi.md §16)は、juiz の型参照(schema)と値(MessagePack)だけを渡す。ROS の型のことは juiz 本体も ABI も知らない。ROS の名前・型・QoS の知識は、すべて juiz_ros2_broker と、その conf と対応表にある。
2. **出すのは型付きの Topic だけ。** 型の無い Topic(型参照を持たない、または `any`)は出さない。汎用の型 `juiz_msgs/msg/Value`(§8)で出すのは opt-in。
3. **取り込むのは conf に並べた ROS 2 の topic だけ。** DDS の発見で見えた topic を自動で juiz に作らない(ROS 2 側の全 topic が流れ込むため)。
4. **型は自動で対応させ、合わないところだけ人が書く。** juiz の schema と ROS の型をフィールド名で対応させ(§7.2)、名前の違いは対応表(§7.4)、形の違いは普通の Process を挟む(§7.5)。変換用の新しいプラグインの種類・ABI は作らない。
5. **同じ値を 2 度届けない。** juiz の値を ROS へ書くのは、その値を作った Process のある juiz だけ(§9)。
6. **ROS 2 の一般的な部分は rustorb-dds 側に置く。** 名前の付け方・RIHS01・.msg からの DynamicType・ros_discovery_info・QoS プロファイルは ROS 2 一般の話なので、rustorb-dds の ROS 2 層に頼む(§13)。juiz_ros2_broker は「ROS の型 ↔ juiz の値」と conf だけを持つ。

## 3. ID と名前

- ブローカーの ID は `ros2://<instance>:<domain_id>`(例 `ros2://robot1:0`)。オブジェクトの ID は `ros2://robot1:0/process/<ns>/<name>::<type>` の形になる。
- ブローカーの名前(`name`)は `<instance>:<domain_id>`。`instance` は英数字・`_`・`-` で 1〜64 字(DDS の topic 名に入れるため、§4.1)。`domain_id` は 0〜232 の整数(DDS の既定のポートの割り当てで使える範囲)。`:<domain_id>` を省いた `ros2://robot1` は `domain_id` 0 とする。
- conf の `name` が無いとき、サーバーは `instance` を `juiz_<ホスト名>_<pid>`(ホスト名の使えない字は `_` に直す)にして、実際の名前として返す(broker-plugin-abi.md §5.3 の `name`)。長さが 64 字を超えるときはホスト名のほうを詰める。conf に `name` が無いとき、ホストは仮の名前の `ros2`(下の `info` の項)を manifest に入れて渡すので、サーバーは `ros2` だけの名前も「書いていない」として扱う(`ros2:0` と書けば instance `ros2` になる)。ほかの juiz から ID で呼ぶ相手は、`name` を書いておくこと(ガイドに書く)。
- `info` に `default_port` は書かない。broker-plugin-abi.md §5.3 の仮の名前は `ros2` になる。
- サーバーは要求の `identifier` が自分を指す `ros2://<自分の名前>/…` なら `core://core/…` に書き換える。これはホストの共通の処理(broker-plugin-abi.md §6.3)がするので、プラグインはしない。
- DDS の要求からは相手の IP アドレスが取れないので、`peer_addr` は長さ 0 にする(`requesting_host_addr` は付かない。Zenoh・IPC と同じ)。
- ネーミングサービス(naming.md)で `ros2` の種類の名前を引くことは、この文書の範囲外(§14)。

## 4. juiz 同士の通り道(CRUD を DDS-RPC で)

### 4.1 トピックと型

- DDS-RPC(rustorb-dds の `rpc::Requester` / `Replier`、Enhanced Service Mapping)で、要求のフレームを 1 つ送り、応答のフレームを 1 つ受け取る。
- トピック名は `juiz/v1/<instance>/crud_Request` と `juiz/v1/<instance>/crud_Reply`。`rt/`・`rq/`・`rr/` で始めないので、ROS 2 の道具には見えない(`ros2 topic list` に出ない)。
- インスタンスごとにトピックを分けるので、同じドメインに juiz がいくつあっても誤配しない(Zenoh の固定の key と違う、zenoh-broker.md §13)。
- 標本の型は 1 つの構造体 `juiz::v1::Frame { sequence<octet> data; }`。`data` はフレーム(large-data.md §3.1)のバイト列そのもの。プラグインはフレームの中を読まない(broker-plugin-abi.md §2 の 2)。大きいフレームは DDS の DATA_FRAG で分けて送られ、同じホストの相手へは rustorb-dds の共有メモリの transport を通る(rustorb-dds の docs/shm.md)。
- QoS は両側とも RELIABLE・VOLATILE・KEEP_ALL(DDS-RPC の既定)。
- (#710 で追加)フレームのヘッダの `trace`(OpenTelemetry の文脈、telemetry.md §7.3)もそのまま運ばれる。プラグインは変えない。§5 以降の ROS 2 の topic・service へは文脈を運ばない(telemetry.md §7.5)。

### 4.2 サーバー

- `server_start` は、そのドメインの DomainParticipant(§4.4)の上に Replier を作り、作れたら戻る。作れなければ `JUIZ_BROKER_ERROR` とエラー文を返す。
- 要求を受けるスレッドは、要求ごとにブロックしてよいスレッドから `host->handle` を呼ぶ(broker-plugin-abi.md §5.3)。要求ごとに並行に処理する(Zenoh と同じく、要求ごとに普通のスレッド)。
- 応答は `send_reply` で、要求を出した Requester にだけ送る(rustorb-dds の docs/rpc.md「応答は求めた requester にだけ」)。
- 同じドメインに同じ `instance` のサーバーが 2 つあると、要求に 2 つ答えが返る。サーバーは起動の後、同じトピックの Replier を発見したら警告を 1 回出す(`another juiz ros2 broker named '<instance>' is on domain <n>`)。止めはしない。

### 4.3 クライアント

- `client_connect` は Requester を作って戻る。相手の発見は待たない。
- 最初の `client_request` は、`wait_for_service` で相手を `connect_timeout_ms`(既定 5000)まで待つ。見つからなければ `JUIZ_BROKER_UNAVAILABLE`、文は `ros2://<name>: no juiz ros2 broker '<instance>' on domain <n>`。
- 応答を `timeout_ms`(既定 10000、Zenoh・IPC と同じ)まで待ち、来なければ `JUIZ_BROKER_TIMEOUT`(`no response within <ms> ms`)。送り直しはしない。
- 応答が 2 つ以上来たら最初のものを使い、2 つ目を見たら警告を 1 回出す(§4.2)。
- 同じ `handle` で並行に呼んでよい(broker-plugin-abi.md §5.4)。要求の SampleIdentity で応答を見分ける。

### 4.4 DomainParticipant

- プラグインは、ドメインごとに DomainParticipant を 1 つだけ作り、そのドメインのサーバー・クライアント・Topic の層で共有する(発見の通信を増やさないため)。最後の使い手が閉じたら消す。
- participant は rustorb-dds-ros2 の `RosParticipant` で作る(USER_DATA に `enclave=/;`、`ros_discovery_info` の書き手を持つ)。juiz 同士の通り道だけではノードを作らないので、ROS 2 の道具にはノードとして出ない。ROS 2 のノードとしての告知は §5.5。
- 参加者の名前(ENTITY_NAME)は付けない(rustorb-dds に付ける口が無いため。Step 3 で変えた、§16)。
- 発見の範囲は ROS 2 と同じ環境変数で決める。`ROS_AUTOMATIC_DISCOVERY_RANGE=LOCALHOST`(Jazzy 以降)か `ROS_LOCALHOST_ONLY=1`(Humble。`ROS_AUTOMATIC_DISCOVERY_RANGE` があればそちらが先)のとき、ループバックのインタフェースだけを使う。そのほかは rustorb-dds の既定(すべてのインタフェース)。participant はドメインごとに共有するので、conf のキーにはしない(プロセスの全体で 1 つに決まる)。

### 4.5 Topic の push

- juiz 同士の Topic の push(サブシステムへの転送)は、qmp・Zenoh と同じく BrokerProxy の要求(§4.3)として送る。ROS 2 の topic(§5)は使わない。juiz 同士は今までどおり juiz の仕組みで届き、§9 の二重配送の規則で ROS 2 の topic とは混ざらない。

## 5. ROS 2 の Topic の層

### 5.1 出す(juiz → ROS)

1. ホストは、その System の Topic に **その System の Process** が publish を始めたとき(ブローカーの起動の時点ですでにあるものを含む)、Topic の情報(名前・型参照)を `topic_publish` でブローカーに渡す(broker-plugin-abi.md §16)。
2. ブローカーは conf(§6)を見て、出す Topic なら、ROS 名(§5.3)と ROS の型(§7)を決めて DataWriter を作り、ハンドルを返す。出さない Topic なら null のハンドルを返す(エラーにしない)。
3. ホストは、その Topic にその System の Process が値を publish するたびに、値を MessagePack にして `topic_write` で渡す。ブローカーは値を ROS の型の DynamicData にして書く(§7.3)。
4. ほかの System から転送されてきた値と、ROS から取り込んだ値は書かない(§9)。

出す Topic の決まり方(conf の `export`、§6):

| `export` | 出す Topic |
|---|---|
| `typed`(既定) | 型付き(型参照があり、`any`・`image` でない)の Topic 全部。conf の `topics` で `direction: none` にしたものを除く |
| `listed` | conf の `topics` に `to_ros` か `both` で書いたものだけ |
| `none` | 出さない(juiz 同士の通り道としてだけ使う) |

- 型の無い Topic は、`generic_value: true`(§8)のときだけ汎用の型で出す。そうでなければ出さず、Topic ごとに 1 回だけ debug のログに理由を出す(`topic 'x' is not exported to ROS 2: it has no type`)。
- `image` の Topic は Step 7(#672)まで出さない(同じく debug のログ)。
- 型を ROS の型に組めない(§7.1 の表で ROS に無い型を含む、名前の規則に合わないなど)ときは、その Topic を出さず、warn のログに理由を出す。ほかの Topic は出す。

### 5.2 取り込む(ROS → juiz)

1. ブローカーは `server_start` の後、conf の `topics` で `from_ros` か `both` にした項目から、juiz の Topic の名前と型参照の一覧を作る(§7)。ホストは `topic_imports` でそれを受け取る(broker-plugin-abi.md §16)。
2. ホストは一覧の各 Topic を作り(まだ無ければ)、ブローカーをその型の publish 側として Topic に登録する(datatype.md §19.2 の型検査が効く)。互換でない subscribe 側があれば、その Topic は取り込まず、error のログに理由を出す。
3. ホストは `topic_subscribe` で、値の渡し先(sink)を渡す。ブローカーは DataReader を作り、標本が来るたびに値を MessagePack にして sink に渡す。ホストはそれを juiz の Topic に push する(その System の subscribe 側とサブシステムへ届く)。
4. 取り込んだ Topic の型は type/list・type/schema に載り(datatype.md §19.4 を Step 2 で広げる、broker-plugin-abi.md §16.6)、接続時の型検査と管理画面の呼び出しフォームが型どおりに働く。

- ROS の型は、conf の `type`(`geometry_msgs/msg/Twist`)で書く。.msg の探し方は §7.6。書かなかったときと .msg が見つからないときは、書き手のノードの ROS 2 の型記述サービスから取る(§7.7、Step 6)。その Topic は型が取れたときに一覧に足す(broker-plugin-abi.md §16.10)。
- juiz の型は、ROS の型から datatype.md §25 の取り込みと同じ規則で作る(§7.2)。`juiz idl import-ros2` で作った .jidl の型と **同じ指紋** になるので、その型を引数に持つ Process をそのまま subscribe 側にできる。

### 5.3 名前の対応

juiz の Topic の名前(ネームスペース付き、`<ns>/<topic>`、#149)から ROS 名を次のように作る。

1. conf の `topics` の項目に `ros_name` があれば、それを使う(`/` で始めなければ頭に `/` を付ける)。
2. 無ければ、`ros_namespace`(§6、既定 `/`)+ juiz の名前。juiz の名前を `/` で区切った各部分を、次の規則で ROS 2 の名前の部分にする。
   - `[A-Za-z0-9_]` 以外の字は `_` に変える。
   - 続く `_` は 1 つにまとめる(ROS 2 は `__` を許さない)。末尾の `_` は残す。
   - 数字で始まる部分は頭に `_` を付ける。
   - 空になった部分は捨てる。
3. 作った名前が juiz の名前と違う(字を直した)ときは、info のログに 1 回出す(`topic 'camera-1/image' is 'camera_1/image' in ROS 2`)。
4. 2 つの juiz の Topic が同じ ROS 名になったら、後から来たものを出さずにエラーのログを出す。`ros_name` で付け替える。

- 取り込む Topic は、conf の項目の `ros_name`(必須)と `juiz`(juiz の Topic の名前、省略時は ROS 名から頭の `/` を除いたもの)で対応させる。juiz の名前は juiz の Topic の名前の規則(ネームスペースの解決は Topic の名前と同じ、#149)に従う。
- DDS の topic 名は `rt` + ROS 名(`rt/robot1/cmd_vel`)。名前に `~`・`{}` の置き換え(ROS 2 の相対名・置換)は使わない。

### 5.4 QoS

既定は ROS 2 の既定(`default` プロファイル: RELIABLE・VOLATILE・KEEP_LAST 10)。conf の `qos`(ブローカー全体)と `topics[].qos`(Topic ごと、全体より優先)で変える。

```yaml
qos:
  profile: sensor_data     # default / sensor_data / system_default。名前の中身は rustorb-dds の ROS 2 層に従う(§13)
  reliability: best_effort # reliable / best_effort
  durability: volatile     # volatile / transient_local
  history: keep_last       # keep_last / keep_all
  depth: 5
```

- `profile` を先に当て、その後ろの個別の項目で上書きする。
- `/map` のように後から来た相手にも届けたい topic は `durability: transient_local` にする(ガイドに書く)。
- 出すとき・取り込むときの両方で同じ書き方を使う。ROS 2 の QoS の合わせ方(書き手 RELIABLE と読み手 BEST_EFFORT はつながる、逆はつながらないなど)は DDS の規則のまま。つながらないとき(QoS の不一致を発見で知ったとき)は warn のログを 1 回出す。

### 5.5 ノードとしての見え方

- ブローカーは ROS 2 のノード 1 つとして `ros_discovery_info` で告知する(無いと `ros2 node list` に出ず、`ros2 topic info -v` のノード名が `_NODE_NAME_UNKNOWN_` になる)。ノード名は conf の `node_name`(既定 `juiz_` + `instance` の使えない字を `_` にしたもの)、ノードのネームスペースは `ros_namespace`。
- ノードが普通に出すサービスのうち、型記述サービス `~/get_type_description` だけを出す(§7.7、Step 6。conf の `type_description_service`)。parameter・ライフサイクルなどは出さない(§14)。

### 5.6 対応するディストリ

| ディストリ | 扱い |
|---|---|
| Jazzy | 正。CI(ros:jazzy の docker イメージ、Step 4)で Fast DDS(既定)と Cyclone DDS の両方と、両向きを確かめる |
| Kilted 以降 | Jazzy と同じ形の間は動く想定。確認は出たときに足す |
| Humble | 動作の確認だけ(CI に入れない)。Humble は型ハッシュ(RIHS01)を見ないので、書いても害はない。型記述サービスが無く、書き手は型ハッシュを載せないので、取り込みには .msg が要る(§7.7) |

ディストリごとにビルドを分けない(ROS 2 に依存しないため)。

## 6. conf

```yaml
brokers:
  - type_name: ros2
    name: robot1:0               # <instance>:<domain_id>(§3)。省略時は自動の instance、ドメイン 0
    timeout_ms: 10000            # juiz 同士の要求の待ち時間(§4.3)
    connect_timeout_ms: 5000
    ros2:                        # ROS 2 の Topic の層。無ければ export: typed の既定で動く
      export: typed              # typed / listed / none(§5.1)
      ros_namespace: /           # 出す topic の ROS 名の頭(§5.3)
      node_name: juiz_robot1     # §5.5
      generic_value: false       # 型の無い Topic を juiz_msgs/msg/Value で出す(§8)
      schema_service: true       # 型の名前から schema を返すサービス /juiz/get_schema(§8.3)
      type_description_service: true  # ノードの型記述サービス ~/get_type_description(§7.7)
      from_juiz: false           # ほかの juiz が出した ROS 2 の topic も取り込む(§9.2)
      msg_paths: [./msg]         # .msg を探す場所(§7.6)
      type_maps: [./ros2_types.yaml]  # 対応表(§7.4)
      qos: { profile: default }  # §5.4
      topics:
        - juiz: cmd_vel                         # juiz の Topic の名前
          direction: to_ros                     # to_ros / from_ros / both / none
          ros_name: /turtle1/cmd_vel
        - ros_name: /scan
          direction: from_ros
          type: sensor_msgs/msg/LaserScan       # 省くと書き手のノードの型記述サービスから取る(§7.7)
          qos: { profile: sensor_data }
        - ros_name: /map
          juiz: map
          direction: from_ros
          type: nav_msgs/msg/OccupancyGrid
          qos: { durability: transient_local, depth: 1 }
        - juiz: camera/image                    # image の Topic は sensor_msgs/msg/Image(§7.10)
          direction: to_ros
          frame_id: camera_optical              # header.frame_id(既定は空)
          qos: { profile: sensor_data }
      export_services: listed    # juiz の Process を ROS 2 の service として出す(§17.3)
      services:                  # ROS 2 の service と Process(§17.1)
        - ros_name: /add_two_ints
          direction: from_ros
          type: example_interfaces/srv/AddTwoInts

broker_proxies:
  - type_name: ros2
    name: robot2:0               # ほかの juiz のブローカーへ(§4.3)
```

- `ros2:` はサーバー(`brokers`)の項目だけで読む。`broker_proxies` の項目の `ros2:` は無視する(Topic の層はサーバーが持つ、broker-plugin-abi.md §16.1)。
- 1 つの System に `ros2` のブローカーは 1 つ(broker-plugin-abi.md §15 の Step 1 のとおり、今の System は同じ種類を 1 つしか持たない)。2 つのドメインに出したいときは System を分ける。
- `direction: both` は、同じ名前の topic を出し、取り込みもする(ROS 2 側に書き手と読み手が両方いる topic)。自分の出したものは受け直さない(§9.1)。
- `direction: none` は `export: typed` のときにその Topic を出さないために書く。
- `frame_id` は、画像の Topic を `sensor_msgs/msg/Image` で出すときの `header.frame_id`(§7.10)。ほかの Topic では使わない。
- `topics` に同じ juiz の名前・同じ ROS 名を 2 度書いたらエラー(サーバーが起動しない)。
- 知らないキーは warn のログに出して無視する(conf の知らないキーの警告、#401 と同じ扱い)。
- conf の相対パス(`msg_paths`・`type_maps`)は conf のファイルからの相対(app-package.md の conf 相対の規則、#284)。ホストは manifest に conf の親ディレクトリの絶対パス `conf_dir` を足すので(broker-plugin-abi.md §5.5、#667)、ブローカーは相対パスを `conf_dir` からの相対として解決する。`conf_dir` が無い(conf を使わずに System を作った)ときはカレントディレクトリからの相対。

## 7. 型の対応

### 7.1 juiz の型 → ROS の型

juiz の schema から ROS の型を組むときの対応。datatype.md §10 の逆向きで、`juiz.ros_type` などの属性(datatype.md §25.3)があればそれを使う。

| juiz | ROS 2 | 属性があるとき |
|---|---|---|
| `boolean` | `bool` | |
| `int` | `int32` | `juiz.ros_type` の型(`int8`・`uint8`・`int16`・`uint16`・`byte`・`char`) |
| `long` | `int64` | `juiz.ros_type` の型(`uint32`・`uint64`) |
| `float` / `double` | `float32` / `float64` | |
| `string` | `string` | `juiz.maxLength: N` → `string<=N`、`juiz.ros_type: wstring` → `wstring` |
| `bytes` | `uint8[]` | `juiz.minItems`・`juiz.maxItems` で固定長・長さ制限 |
| `array<T>` | `T[]` | 両方 N → `T[N]`、`maxItems` だけ → `T[<=N]` |
| `T?` | `T[<=1]`(空なら null) | |
| record | メッセージ(入れ子) | |
| enum | `string`(記号の文字列)。記号を .msg の定数にする | |
| `map<T>` | 無い。その型を含む Topic は出さない(汎用の型なら出せる) | |
| `any` | 無い。同上 | |
| `image` | Topic の型そのものなら `sensor_msgs/msg/Image`(§7.10)。フィールドには来ない(datatype.md §3.3) | |

- 型の名前は §7.8 の規則。juiz_std の型のうち datatype.md §25.2 の表にあるもの(`juiz_std.geometry.Twist` など)は、表を逆に引いて ROS 2 の標準メッセージ(`geometry_msgs/msg/Twist`)にする。値はフィールド名が同じなのでそのまま対応する。
- ROS の型の組み立て(juiz の schema → ROS の型の記述)は juiz_idl に置き(`juiz_idl::ros2::export`、Step 4)、ブローカーと `juiz idl export-ros2`(Step 5)が同じものを使う。書き出した .msg を ROS 2 でビルドしたときの RIHS01 が、ブローカーの出す RIHS01 と一致しなければならない(Step 5 で確かめる)。
- 標準メッセージ(§25.2 の表の 12 種と、それが参照するもの)の .msg は juiz_ros2_broker に同梱する(ROS 2 の common_interfaces・rcl_interfaces、Apache-2.0。同梱するファイルとライセンスはリポジトリの NOTICE に書く)。ROS 2 を入れていない機械でも、標準メッセージに置き換わる型は出せる。

### 7.2 ROS の型 → juiz の型

- datatype.md §10・§25 の取り込みと同じ規則で、ROS の型から juiz の schema を作る。juiz_ros2_broker は juiz_idl の `juiz_idl::ros2` を使い、自分で同じ変換を書かない(`juiz idl import-ros2` と同じ指紋になるようにするため)。
- juiz_std への置き換え(datatype.md §25.2)は既定でする。対応表(§7.4)で変えられる。
- ROS の型の記述(DDS の DynamicType と RIHS01 の計算に使うもの)は、rustorb-dds の ROS 2 層が同じ .msg から作る(§13)。juiz の schema と ROS の型の記述は別々に持ち、値の変換(§7.3)はフィールド名で両者を対応させる。

### 7.3 値の変換

ホストとブローカーの間は MessagePack にした juiz の値(datatype.md §4 の辞書の表し方をそのまま MessagePack にしたもの。`bytes` も base64 の文字列のまま、broker-plugin-abi.md §16.3)。ブローカーはそれと DynamicData の間を、次の規則で変換する。

- **フィールドは名前で対応させる**(対応表の付け替えの後)。juiz の値にあって ROS の型に無いフィールドは捨てる。ROS の型にあって juiz の値に無いフィールドは ROS のゼロ値(datatype.md §25.1 の既定値と同じ)にする。ROS → juiz では、juiz の型の既定値を使う(datatype.md §4 のレコードの読み方)。
- **出すときは Topic の型で読む。** Topic の型は、`topic_publish` で渡された型参照(最初に publish を始めた型付きの Process の戻り値の型、broker-plugin-abi.md §16.2)。後から別の、互換な型(datatype.md §7)の Process が同じ Topic に publish しても、値は Topic の型として読んで(datatype.md §4)書く。
- **数の幅**は範囲を検査して変える(`long` → `int32` など)。範囲外・NaN を整数にするなどで変換できない値は、その標本を書かず(読まず)、Topic ごとに最初の 1 回は warn、以後は debug のログを出す。publish の呼び出しはエラーにしない(Topic の push と同じく、送れない宛先があっても送り手を止めない、#67)。
- `float32`・`float64` の NaN・無限大は、juiz の値では `"NaN"`・`"Infinity"`・`"-Infinity"`(datatype.md §4)。両向きともこの形で変える。
- 固定長配列の長さ・長さ制限は、合わなければ同じく捨てる(切り詰め・埋めはしない)。
- `uint64` で 2^63 以上の値は juiz の `long` に入らないので、ROS → juiz では捨てる(datatype.md §25.1)。
- 定数は値に入れない。

### 7.4 対応表

自動の対応(§7.1・§7.2)を変えたいときに書く YAML。conf の `ros2.type_maps` に並べたファイルを順に読み、後のものが前のものを上書きする。既定の表(datatype.md §25.2 の置き換え表から作ったもの)は juiz_ros2_broker に同梱し、いちばん先に読む。

```yaml
format: 1
types:
  # juiz の型と ROS の型を対応させる。両向きに使う
  - juiz: robot.geometry.Pose2D           # juiz の完全名。指紋まで固定するなら robot.geometry.Pose2D@sha256:…
    ros: geometry_msgs/msg/Pose2D
    fields:                               # juiz のフィールド名: ROS のフィールド名。同じ階層の名前だけ
      theta: theta
  - juiz: juiz_std.geometry.Point3D
    ros: geometry_msgs/msg/Point
  # 既定の置き換えをやめる(ROS の型を ros2.* のまま取り込む)
  - ros: geometry_msgs/msg/Twist
    std_map: false
  # 独自型の ROS の名前を変える(§7.8 の名前の規則の代わり)
  - juiz: acme.robot.Status
    ros: acme_msgs/msg/RobotStatus
```

- `fields` は同じ階層のフィールド名の付け替えだけ。入れ子をほどく・まとめる、単位を変えるなど形の違う変換は書けない(§7.5 で Process を挟む)。
- `fields` に書かないフィールドは同じ名前で対応させる(§7.3)。
- `juiz` と `ros` の両方を書いた項目の ROS の型は、.msg が見つからなければならない(§7.6)。見つからなければ、それを使う Topic を出さず・取り込まず、warn のログを出す。
- 1 つの juiz の型に 2 つの ROS の型、1 つの ROS の型に 2 つの juiz の型を書いたら、後のものを使い warn のログを出す。
- 表は起動の時に読む。読めない・形が合わないファイルはエラー(サーバーが起動しない)。

### 7.5 形の違う変換

形が違う型(`robot.geometry.Pose2D` の `position.x` を `geometry_msgs/msg/Pose2D` の `x` にする、単位を変えるなど)は、普通の Process を間に挟んで変える。

```text
juiz の Topic pose ─> 変換 Process(どの言語でも書ける)─> juiz の Topic ros/pose(ROS の型を取り込んだ型)─> ブローカー ─> /pose
```

- 変換 Process の戻り値の型を、`juiz idl import-ros2` で取り込んだ ROS の型(`ros2.geometry_msgs.msg.Pose2D`)にすれば、§7.1 の規則でそのまま `geometry_msgs/msg/Pose2D` として出る(名前空間 `ros2.*` は ROS の型に戻す、§7.8)。
- 新しい実装は要らない。ガイドとサンプルで見せる(Step 9・10)。

### 7.6 .msg の探し先

ROS の型の .msg(と .srv・.idl)は、次の順に探す。

1. conf の `ros2.msg_paths` のディレクトリ(`<dir>/<package>/msg/<Name>.msg`、無ければ `.idl`)
2. 環境変数 `AMENT_PREFIX_PATH` の `<prefix>/share/<package>/msg/`(ROS 2 を source した環境)
3. juiz_ros2_broker に同梱した標準メッセージ(§7.1)

- 探し方は datatype.md §25.1 の参照先の探し方と同じ。見つからなければ、その型を使う Topic を出さず・取り込まず、warn のログに探した場所を出す。
- `.msg` から ROS の型の記述を作るのは rustorb-dds の ROS 2 層(§13)、juiz の schema を作るのは juiz_idl(§7.2)。同じファイルを両方が読む。

### 7.7 型記述サービス(Step 6)

ROS 2 Jazzy 以降の rclcpp・rclpy のノードは、既定で型記述サービス `~/get_type_description`(REP-2016、型 `type_description_interfaces/srv/GetTypeDescription`)を出し、自分の publisher・subscription・service の型の記述(REP-2011 の型の記述、RIHS01 を計算する元)を答える。ブローカーはこれを取る側と出す側の両方で使う。

**取る(ROS → juiz)。**

1. 取り込む topic の `type` を省いたとき、または `type` の .msg が §7.6 で見つからないとき、その取り込みを待たせる(起動の時点の `topic_imports` の一覧には入れない)。info のログに 1 回出す。
2. 待っている取り込みは、ブローカーのスレッドが 0.5 秒ごとに見直す。DDS の発見(SEDP)で、その topic(`rt/<name>`)のほかの participant の書き手を探す。書き手の型の名前は DDS の型の名前(`pkg::msg::dds_::Name_`)から、型ハッシュは書き手の USER_DATA の `typehash=RIHS01_…;` から取る。`type` を書いていれば、その型の書き手だけを見る。
3. `type` を省いていて、書き手の型の .msg が手元にあり(§7.6)型ハッシュが合えば、それを使う(サービスは聞かない)。
4. そうでなければ、書き手と同じ participant にある `rq/<…>/get_type_descriptionRequest` の読み手(そのプロセスのノードの型記述サービス)を順に試し、型の名前と型ハッシュで聞く(`include_type_sources: true`)。サービスの型は juiz_ros2_broker に同梱した Jazzy の .msg・.srv から作る。書き手のノードを `ros_discovery_info` から引かず、participant のサービスを順に試すのは、1 つのプロセスにノードがいくつもあっても、どれかが答えるため。
5. 答えの記述の型ハッシュが書き手のものと同じことを確かめ、型と参照している型の .msg の文を作る。`type_sources` に encoding `msg` の文があればそれを使い(定数・コメントが残る)、無い型は記述から書く(既定値は記述の `default_value` を書く。読めなければ書かない)。作った文から組み直した型の RIHS01 が書き手のものと同じでなければ使わない。
6. 文を TypeLibrary(ROS の型)と juiz_idl の `Ros2ImportOptions::texts`(juiz の型)に渡し、§7.2 と同じに取り込む。juiz の型は、その .msg を `juiz idl import-ros2` で取り込んだ型と同じ指紋になる(記述から書いた文に定数とコメントは無いので、`type_sources` が無ければ定数(`juiz.constants`)と説明は入らない)。
7. 一覧に足して、ホストに知らせる(broker-plugin-abi.md §16.10)。ホストは Topic を作り、型を型の登録所に載せ、先に subscribe していた Process にもつなぐ。
- 書き手が見えない・サービスが見えないあいだは、黙って待つ(trace のログ)。書き手が型ハッシュを載せていない(Humble)・答えが `successful: false`・型を組めないときは、warn のログを 1 回出し(以後は debug)、5 秒ごとに試し直す。
- ホストが古く、知らせる口が無い(§16.10 より前の juiz)ときは warn のログを 1 回出す。その Topic は取り込まれない。
- 取った型を .jidl にするのは `juiz idl import-ros2 --from-system`(動いている juiz の型の登録所から、§7.9 の export-ros2 の `--from-system` と同じ形)。ブローカーが型の登録所に載せた `ros2.<pkg>.msg` の型を、`juiz idl import-ros2` が .msg から書くのと同じ .jidl にする(`juiz_idl::ros2::import_ros2_types`)。`-t <pkg>/msg/<Name>`(か juiz の完全名)で選ぶ。省けば ROS 2 のメッセージの型を全部。

```sh
juiz -s http://robot1:8000 idl import-ros2 --from-system -o types/
juiz -s http://robot1:8000 idl import-ros2 --from-system -t acme_msgs/msg/Foo -o types/
```

**出す(juiz → ROS)。** ブローカーのノードは `~/get_type_description`(`/<ros_namespace>/<node_name>/get_type_description`)を出す。

- 答えるのは、ブローカーが出している・取り込んでいる Topic の ROS の型(要求の `type_hash` で引き、`type_name` も合うもの。`type_hash` が空なら名前だけで引く)。型の記述は rustorb-dds-ros2 の型の記述(RIHS01 の元と同じ。`default_value` は空)。`include_type_sources` なら、知っている .msg の文(探し先のファイル、出すときに juiz の型から作った文、同梱の文、型記述サービスから取った文)を encoding `msg` の `type_sources` に入れる。
- 知らない型には `successful: false`、`failure_reason: "Type not currently in use by this node"`(rcl と同じ文)で答える。
- conf の `type_description_service: false` で出さない。

**Humble。** 型記述サービスが無く、書き手は USER_DATA に型ハッシュを載せないので、取り込みには .msg が要る(§5.6)。書き手が型ハッシュを載せていないときは、warn のログで `msg_paths` に .msg を置くよう案内する。

**DDS の TypeObject。** DDS-XTypes の TypeObject(SEDP の `PID_TYPE_INFORMATION` と TypeLookup サービス)からも型は組めるが、ROS 2 の型の記述(RIHS01・フィールドの型の ID)は DDS の型からは一意に戻らない(`char` と `uint8`、`.msg` の `byte` と `octet` など)ので、取る道には使わない。rmw ごとに TypeObject が出ているかは juiz_ros2_broker の ROS 2 の CI(scripts/ros2-interop.sh の TYPEOBJECT 行)で調べた。Jazzy では、rmw_fastrtps_cpp・rmw_cyclonedds_cpp のどちらでも、rclcpp(`demo_nodes_cpp` の talker、std_msgs/msg/String)・rclpy(独自型 probe_msgs/msg/Probe)の書き手から TypeObject は取れなかった(TypeLookup で型が組めない)。なので TypeObject に頼る道はそもそも使えない(§16 の Step 6)。

### 7.8 型名の規則(独自型)

juiz の名前付き型の完全名から ROS の型の名前を作る規則。対応表(§7.4)に書いた型と、§7.1 の juiz_std の置き換えの型にはこれを使わない。

- 名前空間 `ros2.<pkg>.msg`(取り込んだ型)は、そのまま `<pkg>/msg/<Name>` に戻す。
- それ以外は、名前空間の `.` を `_` にして英小文字にし、`_msgs` を付けたものをパッケージ名、型の名前をメッセージ名にする: `acme.robot.Foo` → `acme_robot_msgs/msg/Foo`、`juiz_std.geometry.Pose2D` → `juiz_std_geometry_msgs/msg/Pose2D`。
- パッケージ名は ROS 2 の規則(`[a-z][a-z0-9_]*`、`__` を含まない)、メッセージ名は `[A-Z][A-Za-z0-9]*` でなければならない。合わない名前(英小文字で始まる型の名前、`_` を含む型の名前など)は、その型を使う Topic を出さず、warn のログで対応表(§7.4)に書くよう案内する。自動では直さない(直した名前が別の型とぶつかるのを避けるため)。
- 大文字・小文字の違いだけの 2 つの名前空間が同じパッケージ名になったら、後のものを出さずに warn のログを出す。
- 型の指紋が変わると ROS の型も変わる(RIHS01 も変わる)。juiz で互換な変更(既定値つきのフィールドを足す)でも ROS では別の型になるので、ROS 側の型付きのコードは `juiz idl export-ros2`(Step 5)をやり直す必要がある(ガイドに書く)。

### 7.9 juiz idl export-ros2(Step 5)

juiz の型を、ROS 2 のメッセージのパッケージに書き出す道具。ROS 2 の側で juiz の Topic を型付きのコード(rclcpp・rclpy)で読み書きするために使う。

```sh
juiz idl export-ros2 robot.jidl -o ros2_ws/src                 # .jidl・.avsc から(import した先も読む)
juiz idl export-ros2 app-0.1.0.juizapp -o ros2_ws/src          # .juizapp の types/ の .jidl・.avsc から
juiz -s http://robot1:8000 idl export-ros2 --from-system -o ros2_ws/src   # 動いている juiz の type/list・type/schema から
juiz idl export-ros2 robot.jidl -t acme.robot.Status -o ros2_ws/src       # 型を選ぶ(参照している型も書く)
```

- パッケージごとに `<pkg>/package.xml`(format 3、`rosidl_interface_packages`)・`<pkg>/CMakeLists.txt`(`rosidl_generate_interfaces`)・`<pkg>/msg/<Name>.msg` を書く。colcon でそのままビルドできる。
- .msg の文は `juiz_idl::ros2::export_ros2`(§7.1)の文そのもの。ブローカーも同じ文から ROS の型を作るので、ビルドした型の RIHS01 はブローカーの出すものと同じになる。
- 型の名前は §7.8 の規則。ROS 2 の標準メッセージに置き換わる juiz_std の型(§7.1)と、取り込んだ型(`ros2.<pkg>.msg`、元のパッケージが ROS 2 の側にある)は書かず、参照するパッケージの `depend` にする。取り込んだ型も書くときは `--include-ros2`。
- `-t` を書かなければ、読んだレコードを全部書く。ただし juiz_std と `ros2.*` の型は起点にしない(参照されたときだけ書く)。ROS の型にできないレコード(`map`・`any` を含む、名前の規則に合わないなど)は warn を出して飛ばす。`-t` で選んだ型が ROS の型にできなければエラー。enum はメッセージにしない(フィールドの `string` と定数になる、§7.1)。
- 対応表(§7.4)と同じことを引数で書く: `--map <juiz>=<pkg>/msg/<Name>`(ROS 2 の側にある型にする。.msg は書かない)、`--rename <juiz>=<pkg>/msg/<Name>`(名前だけ変えて書く)、`--no-std-map`(標準メッセージに置き換えない)。ブローカーの対応表と同じにしないと、ROS の型が合わない。対応表のファイルを読む口は作らない(後で要れば足す)。
- package.xml の `version`・`maintainer`・`license` は `--pkg-version`(既定 `0.0.0`)・`--maintainer`(既定 `juiz <nobody@example.com>`)・`--license`(既定 `TODO`)。
- `--from-system` と .juizapp は `juiz idl` だけが読む(`juiz-idl` は .jidl・.avsc だけ。juiz_idl に HTTP と zip を持ち込まないため)。`--from-system` は型の登録所のレコードを全部読む(juiz_std の型も載っているが、上のとおり起点にしない)。
- juiz で互換な変更でも ROS では別の型になる(§7.8)。juiz の型を変えたら書き出し直してビルドし直す。

### 7.10 画像など大きなデータ(Step 7)

画像は、値を 1 つずつ変換せずに運ぶ。ホストとブローカーの間は画素の生バイトをポインタで渡し(broker-plugin-abi.md §16.11)、ブローカーはそれを `sensor_msgs/msg/Image` の `data` にそのまま入れる。点群などほかの大きな型は今までどおり値で運ぶ(§7.10.3)。

#### 7.10.1 juiz の画像 → sensor_msgs/msg/Image(出す)

- Topic の型が `image`(その Topic に publish する Process の戻り値の型、datatype.md §3.3)なら、`sensor_msgs/msg/Image` で出す。`topics[].type` に別の型を書いたら出さず warn。汎用の型(§8)にはしない。
- 値は `header.stamp` = 書いた時刻(ブローカーの時計)、`header.frame_id` = conf の `topics[].frame_id`(既定は空)、`height`・`width`、`encoding` は下の表、`is_bigendian` = 0、`step` = 本体の `stride`、`data` = 画素のバイト列。
- 型の無い Topic に画像を書く Process(戻り値の型を書いていない Process)の画像は出さない(Topic の型が `image` でないため)。

| juiz の形式(large-data.md §3.4) | ROS の `encoding` |
|---|---|
| `l8` / `la8` | `mono8` / `8UC2` |
| `rgb8` / `rgba8` | `rgb8` / `rgba8` |
| `l16` / `la16` | `mono16` / `16UC2` |
| `rgb16` / `rgba16` | `rgb16` / `rgba16` |
| `rgb32f` / `rgba32f` | `32FC3` / `32FC4` |

#### 7.10.2 sensor_msgs/msg/Image → juiz の画像(取り込む)

- `type: sensor_msgs/msg/Image` の取り込みは、既定で型 `image` の Topic にする(`image` の引数の Process がそのままつながる)。`header` は捨てる。`header` も要るとき、または juiz に無い形式の画像を受けるときは、対応表(§7.4)に `- ros: sensor_msgs/msg/Image` と `std_map: false` を書くと、今までどおりレコード `ros2.sensor_msgs.msg.Image`(`data` は `bytes`)で取り込む。`juiz idl import-ros2` は今までどおりレコードにする(datatype.md §25.1。juiz の型の記述に `image` のフィールドは書けないため)。
- ホストが本体を受け取れない(#672 より前の juiz、broker-plugin-abi.md §16.11)ときは、info のログを 1 回出してレコードで取り込む。
- `encoding` は次のとおり juiz の形式にする。BGR の並びは RGB に並べ替え、`is_bigendian` = 1 の 16 bit・32 bit の値はリトルエンディアンに並べ直す(このときだけ画素を写す。行の終わりの余白も詰める)。それ以外は `data` を `step` のまま渡し、余白はホストが取り除く。

| ROS の `encoding` | juiz の形式 |
|---|---|
| `mono8`・`8UC1` / `8UC2` | `l8` / `la8` |
| `rgb8`・`8UC3`・`bgr8` / `rgba8`・`8UC4`・`bgra8` | `rgb8` / `rgba8` |
| `mono16`・`16UC1` / `16UC2` | `l16` / `la16` |
| `rgb16`・`16UC3`・`bgr16` / `rgba16`・`16UC4`・`bgra16` | `rgb16` / `rgba16` |
| `32FC3` / `32FC4` | `rgb32f` / `rgba32f` |

- 表に無い `encoding`(`32FC1` の深度画像、`bayer_*`、`yuv422` など)と、`step`・`data` の長さが合わない標本は捨てる(Topic ごとに最初の 1 回は warn、以後は debug、§7.3)。深度画像は `16UC1`(mm)なら `l16` で届く。`32FC1` を受けたいときはレコードで取り込む。
- `8UC3`・`8UC4` はチャンネルの意味が決まっていないので、並べ替えずに RGB・RGBA として渡す。

#### 7.10.3 CompressedImage と PointCloud2

- **`sensor_msgs/msg/CompressedImage`** は値で運ぶ(レコード `ros2.sensor_msgs.msg.CompressedImage`、`format`・`data` の `bytes`)。圧縮した画像は小さい(720p の JPEG で 100 KB ほど)ので、base64 の重さは小さい。ブローカーは開かない(JPEG・PNG を開いて `image` にするのは、ユーザーの Process で、§7.5 と同じ考え)。juiz の画像を圧縮して出したいときも Process を挟む。
- **`sensor_msgs/msg/PointCloud2`** も値で運ぶ(レコード `ros2.sensor_msgs.msg.PointCloud2`、`fields` は `PointField` の配列、`data` は `bytes`)。juiz に点群の型が無く、フィールドの並びは点群ごとに違うため。`data` は MessagePack の中で base64 の文字列になるので、画像より遅い(§7.10.4 の数字)。生バイトで運ぶのは、juiz に点群の型(か、バイト列のカプセル、large-data.md §9)ができたときに決める(§14)。
- `Image`・`CompressedImage`・`PointCloud2`・`PointField` の .msg はブローカーに同梱する(§7.1 の標準メッセージと同じ、NOTICE)。ROS 2 を入れていない機械でも取り込める・出せる。

#### 7.10.4 速さ

juiz_ros2_broker の ROS 2 CI(ros:jazzy、GitHub の ubuntu-24.04 ランナー、4 コア Xeon 6975P-C、2026-11-29、`scripts/ros2-image-bench.sh`)。rclpy のノードが `/image_in`(`/cloud_in`)に 1 つ書き、中継が `/image_out`(`/cloud_out`)に書き戻したものを受けるまでの時間(30 回の中央値、ms)。「juiz」は juiz の中継(取り込み → `image` の Process → 出す、`examples/ros2_image_relay.rs`)、「rclpy」は同じことを rclpy のノードでした ROS 2 同士の中継(同じ rmw 同士)。同じマシンの中。

| 値 | juiz(Cyclone DDS) | rclpy(Cyclone DDS) | juiz(Fast DDS) | rclpy(Fast DDS) |
|---|---|---|---|---|
| 720p rgb8 の画像(2.8 MB) | 5.6 | 5.1 | 5.7 | 6.0 |
| 4K rgb8 の画像(24.9 MB) | 137 | 89 | 86 | 54 |
| PointCloud2 10 万点(1.6 MB、値の道) | 9.0 | 3.1 | 8.0 | 1.9 |

- 720p は ROS 2 同士とほぼ同じ。4K は 1.5 倍ほどかかる(rustorb-dds の UDP での分割と組み立て。ROS 2 同士は同じマシンの共有メモリの経路を使えることがある)。速くするのは rustorb-dds の側(大きな標本の送り方、共有メモリの経路)。
- PointCloud2 は値の道(`data` が MessagePack の中で base64 の文字列になる)なので 3〜4 倍かかる。生バイトの道は §14。

## 8. 汎用の型 juiz_msgs/msg/Value(Step 5)

型の無い Topic や ROS の型に組めない型(`map`・`any` を含む)を、opt-in で出すための ROS の型。juiz 同士が ROS 2 の網を通るときにも使える。

### 8.1 型

```text
# juiz_msgs/msg/Value
string type_name      # juiz の型の表示名(datatype.md §5.2)。型なしは空
string fingerprint    # juiz の型の指紋 sha256:…。型なしは空
string encoding       # "msgpack"(既定)か "json"
uint8[] data          # 値。中身は encoding による
```

```text
# juiz_msgs/srv/GetSchema
string type_name      # juiz の完全名か識別子(<完全名>@sha256:…)
string fingerprint    # 空なら問わない
---
string identifier     # <完全名>@sha256:…
string schema         # type/schema と同じ JSON(datatype.md §19.4)
string jidl           # JIDL の宣言
```

- 値は datatype.md §4 の辞書の表し方。`msgpack` はそれを MessagePack にしたもの(ホストとブローカーの間の形と同じ、broker-plugin-abi.md §16.3。`bytes` は base64 の文字列、NaN・無限大は文字列)。`json` は同じものを UTF-8 の JSON にしたもの。
- `juiz_msgs` は juiz_ros2_broker のリポジトリの `ros2/juiz_msgs/` に置く ROS 2 のパッケージ(ament_cmake、colcon でビルドできる)。ブローカーは同じ .msg・.srv をライブラリに埋め込む(ROS 2 を入れない機械でも出せる)。

### 8.2 出す・取り込む

- 汎用の型で出すのは、(1) `generic_value: true` のときの型の無い Topic と、ROS の型に組めない型付きの Topic(§5.1 で warn にしていたもの。代わりに info のログ)、(2) `topics[].type: juiz_msgs/msg/Value` と書いた Topic(型があっても汎用の型で出す)。`image` の Topic は汎用の型でも出さない(Step 7)。
- 出すとき: `encoding` は `msgpack`、`data` はホストから受け取った MessagePack をそのまま入れる。`type_name`・`fingerprint` は Topic の型のもの(型なしは空)。
- 取り込むとき(`direction: from_ros`・`both` で `type: juiz_msgs/msg/Value`): 型の無い juiz の Topic にする(型参照は付けない。起動の時点では、来る値の型が分からないため)。`msgpack` はそのまま、`json` は読んで MessagePack にして届ける。ほかの `encoding` と読めない `data` は、その標本を捨てる(§7.3 と同じログ)。

### 8.3 型の名前から schema を引くサービス /juiz/get_schema

- ブローカーは、ROS 2 のサービス `/juiz/get_schema`(型 `juiz_msgs/srv/GetSchema`)の server になる(`schema_service: false` で出さない)。名前は ROS 名の頭(`ros_namespace`)によらず固定。
- 答えるのは、そのブローカーが出している・取り込んでいる Topic の型と、その中の名前付き型だけ。**知らない型の要求には答えない**(同じドメインの juiz がみな同じ名前の server になるので、知っている juiz だけが答える。ROS 2 の client は最初の応答を使う)。呼ぶ側は待ち時間を決めて呼ぶ。
- `type_name` が識別子(`@sha256:` 付き)なら指紋も合うものだけ、完全名だけなら `fingerprint` が空でなければそれも合うものだけを答える。同じ完全名で指紋の違う型を知っていて、指紋を問わない要求なら、最初に知った型を答える。

### 8.4 ROS 側で中身を開くライブラリ

`juiz_msgs` のパッケージに入れる(§8.1 と同じ場所)。どちらも中身を言語の値の木にするだけで、型による検査はしない(型は §8.3 で引ける)。

- **Python**: モジュール `juiz_value`(`ament_python_install_package`、依存なし)。`juiz_value.decode(msg)` が `dict`・`list`・`str`・`int`・`float`・`bool`・`None` の木を返す(MessagePack の読み手を内蔵、`json` は標準の `json`)。`juiz_value.encode(value, type_name="", fingerprint="")` が `juiz_msgs.msg.Value` を作る。`juiz_value.get_schema(node, type_name, fingerprint="", timeout_sec=2.0)` が §8.3 を呼んで `dict`(schema の JSON を読んだもの)か `None` を返す。
- **C++**: ヘッダ 1 つ `juiz_msgs/value.hpp`(C++17、ヘッダだけ、依存なし)。`juiz_value::Value`(null・bool・整数・実数・文字列・バイト列・配列・辞書の木)と、`juiz_value::decode(const std::vector<uint8_t>&, const std::string& encoding)`(`juiz_msgs::msg::Value` を渡す多重定義も)。`json` は読まずにエラー(`juiz_value::DecodeError`)にする(JSON の読み手を持ち込まないため。ブローカーが出すのは `msgpack` だけ)。

## 9. 輪と二重配送

### 9.1 自分の出したものを受け直さない

- ブローカーは、自分の DomainParticipant が書いた標本を取り込まない(書き手の participant の GUID で見分ける)。`direction: both` の topic で、出した値がまた juiz に戻らないようにするため。
- ホストは、ブローカーから届いた値(§5.2 の 3)を、その Topic の push で同じブローカーの `topic_write` に渡さない(broker-plugin-abi.md §16.4。Topic の `PUSHED_FROM` と同じ考え、#478)。

### 9.2 同じ網に juiz がいくつもあるとき

juiz の Topic は、サブシステム・主系の間を juiz の仕組み(topic_push)で届く。そこに ROS 2 の topic でも届くと、同じ値が 2 度届く。次の 2 つで防ぐ。

1. **ROS に書くのは、値を作った System だけ。** ホストは、その System の Process が publish した値だけを `topic_write` に渡し、ほかの System から転送されてきた値(`PUSHED_FROM` がある)は渡さない。juiz の木の中で 1 つの値が ROS 2 に書かれるのは 1 回になる。
2. **juiz が書いた ROS 2 の topic は、既定で取り込まない。** ブローカーの DataWriter は USER_DATA に `juiz=<System の UUID>;` を載せる(ROS 2 の `typehash=…;` と同じ `key=value;` の並び)。取り込む側のブローカーは、その印のある書き手の標本を捨てる。juiz 同士は juiz の仕組みで届くはずだから。juiz の木でつながっていない別の juiz の Topic を ROS 2 経由で受けたいときは `from_juiz: true` にする。

- ROS 2 の rmw が USER_DATA の知らない key を無視することは、Step 4 で Fast DDS・Cyclone DDS の両方で確かめる。
- 1 の規則のため、サブシステムで動く Process の値は、そのサブシステムに `ros2` のブローカーが無ければ ROS 2 に出ない(主系のブローカーは書かない)。出したい System の conf にブローカーを書く(ガイドに書く)。

## 10. エラーとログ

| 起きたこと | 扱い |
|---|---|
| conf・対応表が読めない、`topics` の重複 | `server_start` がエラー(サーバーが起動しない) |
| DomainParticipant・Replier を作れない | `server_start` がエラー |
| 1 つの Topic を出せない・取り込めない(型が組めない、.msg が無い、名前がぶつかる) | その Topic だけ使わない。warn のログ(Topic ごとに 1 回) |
| 値を変換できない(§7.3) | その標本を捨てる。最初の 1 回は warn、以後は debug |
| QoS が合わずにつながらない | warn のログ(Topic ごとに 1 回) |
| 同じ instance のサーバーがある | warn のログ(§4.2) |
| juiz 同士の要求の失敗 | §4.3 と broker-plugin-abi.md §7.1 のとおり |

ログは broker-plugin-abi.md §3.4 のホストのログの口に出す(target は `juiz_ros2_broker`)。

## 11. 配布とテスト

- `juiz broker install ros2` で入れる(broker-plugin-abi.md §10)。§10.3 の名前の表に `ros2` → `https://github.com/OpenJUIZ/juiz_ros2_broker` を足す(Step 3)。
- juiz_ros2_broker は crates.io に出さない。juiz_sdk・テストの juiz_core・broker_suite は juiz の git の依存(Zenoh と同じ、broker-plugin-abi.md §15 の Step 4)。juiz_idl は crates.io の版でよい(型の変換だけに使い、ABI の境界を越えないため)。rustorb-dds と rustorb-dds-ros2 は crates.io の同じ版(0.4.0 から)。
- テスト:
  - juiz 同士: broker_suite(Step 3)。broker_suite の `RemoteBroker::address` で、テストのポートから `t<ポート>:77` の名前を作る(ドメイン 77)。発見はループバックだけにする(`ROS_AUTOMATIC_DISCOVERY_RANGE=LOCALHOST`、§4.4)。
  - ROS 2 の Topic の層: ROS 2 を使わない、rustorb-dds の読み手・書き手を相手にした単体テスト(名前、型、値の変換、輪と二重配送の規則)を本体の CI で、ros:jazzy の docker イメージの別ジョブで `ros2 topic echo`・`ros2 topic pub`・demo の talker / listener との両向きを、Fast DDS と Cyclone DDS で(Step 4)。ROS 2 のジョブは時間がかかるので、PR では変更のあったときだけ走らせてよい。
  - `juiz_idl::ros2::export` の RIHS01 が ROS 2 でビルドした .msg と一致すること(Step 5、同じ docker のジョブ)。`juiz idl export-ros2` で書いたパッケージを colcon でビルドし、`ros2 topic info -v` で juiz の書き手と ROS 2 の読み手の型ハッシュを比べる。書いたファイルを rustorb-dds の ROS 2 層で読んだ型ハッシュがブローカーのものと同じことは本体の CI の単体テストで見る。
- 対応する OS は `juiz broker install` の 5 つのターゲット(broker-plugin-abi.md §10.1)。ROS 2 と通じることの確認は Linux だけ。

## 12. juiz 本体に足すもの

| 場所 | 足すもの | Step |
|---|---|---|
| broker-plugin-abi.md §16 | Topic の口(入口の表の後ろの項目、`info` の `topic`) | 0(この PR)・2 |
| juiz_sdk `broker_cabi` | Topic の口のグルーとホスト側の受け渡し | 2 |
| juiz_core の Topic | 出す・取り込むの渡し口、`PUSHED_FROM` とブローカーから来た印による書き戻しの止め方(§9) | 2 |
| juiz_core の型の登録所 | ブローカーが取り込んだ Topic の型を type/list・type/schema に載せる(datatype.md §19.4) | 2 |
| `brokers/tcp_test_broker` | Topic の口の試験(§16.7) | 2 |
| juiz_idl `ros2::export` と `juiz idl export-ros2` | juiz の schema → ROS の型の記述と .msg | 4・5 |
| broker-plugin-abi.md §10.3 | 名前の表に `ros2` | 3 |

## 13. rustorb-dds に頼むこと(Step 1、#666)

ROS 2 一般の部分。rustorb-dds の小さなクレート(案 `rustorb-dds-ros2`)か `rustorb-dds` の feature に置く。juiz の issue の外(rustorb-dds のリポジトリで作業する)で、#666 は追跡用。

1. **名前の付け方。** topic の `rt/<name>`、service の `rq/<name>Request`・`rr/<name>Reply`、型の `<pkg>::msg::dds_::<Name>_`・`<pkg>::srv::dds_::<Name>_Request_` / `_Response_`。ROS 2 の名前(topic・ノード・ネームスペース)の検査。
2. **.msg / .srv / .idl から ROS の型の記述と DynamicType を作る。** 入れ子・配列(可変・固定・長さ制限)・長さ制限の文字列・既定値・定数(型には入れない)。探し先は呼び出し側が渡すディレクトリの並びと `AMENT_PREFIX_PATH`。
3. **RIHS01 の型ハッシュ(REP-2011)の計算**と、DataWriter・DataReader の USER_DATA に `typehash=RIHS01_…;` を載せること。ほかの `key=value;`(§9.2 の `juiz=…;`)を並べて載せられること。
4. **`ros_discovery_info` でのノードの告知**(ParticipantEntitiesInfo。ノード名・ネームスペースと、そのノードの reader・writer の GID。足し外しのたびに出し直す)。
5. **QoS のプロファイル名**(`default`・`sensor_data`・`system_default` など)から QoS への対応。
6. **受け取った標本の書き手を知ること。** SampleInfo から書き手の participant の GUID と、発見した書き手の USER_DATA を引けること(§9 の輪と二重配送の規則のため)。
7. **DynamicData と名前付きの木の値の行き来。** フィールド名で読み書きでき、数の幅・配列の長さが合わなければエラーになる API(juiz の値への変換、§7.3)。今の DynamicData の API で足りれば、それでよい。
8. **ROS 2 の型記述サービスの client**(REP-2016、`type_description_interfaces/srv/GetTypeDescription`)。Step 6 で使う。後回しでよい。
9. 1〜5 を ROS 2 Jazzy の Fast DDS・Cyclone DDS と両向きで確かめる試験(今の interop/ros2.sh の広げ)。Linux・macOS・Windows でビルドできること。
10. **service の endpoint をノードに数えること**(Step 8 で足した、#673)。DDS-RPC の Replier・Requester の読み手・書き手を `Node` の endpoint として `ros_discovery_info` に載せる口(`ros2 node info` に service が並ぶように)。まだ無い(§17.3)。

DDS-RPC をバイト列の型(`sequence<octet>`)で使うこと(§4.1)は、今の `RpcConfig::with_topics` でできる(rustorb-dds の docs/rpc.md)。

## 14. 範囲外(後で決めること)

- ROS 2 の action・parameter・ライフサイクル、ノードとしての標準のサービスを出すこと(型記述サービスだけは出す、§7.7)。
- ROS 2 の service の型を、相手のノードの型記述サービスから取ること(取り込みの `type` を省くこと、§17.1)。
- ROS 2 の service の要求を並行に処理すること(§17.3 はサービスごとに 1 つのスレッド)。
- `PointCloud2` などの `uint8[]` を、MessagePack(base64)を通さずに生バイトで運ぶこと。`CompressedImage` を開いて juiz の `image` にすること(§7.10.3)。
- juiz に無い画素の形式(`32FC1` の深度画像、Bayer、YUV)を `image` にすること(§7.10.2)。
- `/tf`・`/tf_static` と Transformations のつなぎ。
- DDS Security(rustorb-dds の feature `security`)。最初は平文で、信頼できる網の中で使う(Zenoh と同じ)。
- rmw_zenoh の相手(ROS 2 側を rmw_zenoh にした網)。
- ネーミングサービス(naming.md)で `ros2://` の名前を引くこと、DDS の発見で相手の juiz を見つけること。
- 発見で見えた ROS 2 の topic を全部自動で取り込むこと(§2 の 3)。
- 1 つの System で 2 つのドメインに出すこと(§6)。

## 15. Step との対応

| Step | issue | この文書の節 |
|---|---|---|
| 0 仕様書 | #665 | 全体、broker-plugin-abi.md §16 |
| 1 rustorb-dds の ROS 2 層 | #666(rustorb-dds で作業) | §13 |
| 2 ABI の Topic の口とホスト | #667 | §5.1・§5.2 のホストの側、§9、§12、broker-plugin-abi.md §16 |
| 3 juiz_ros2_broker と juiz 同士の CRUD、install | #668 | §3、§4、§6 の `name`・`timeout_ms`、§11 |
| 4 ROS 2 の Topic の層(両向き)と CI | #669 | §5、§6、§7.1〜§7.6、§7.8、§9、§10、§11 |
| 5 `juiz idl export-ros2` と汎用の型 | #670 | §7.1 の export、§7.8、§7.9、§8 |
| 6 型記述サービス | #671 | §7.7 |
| 7 画像など大きなデータ | #672 | §6 の `frame_id`、§7.10、broker-plugin-abi.md §16.11 |
| 8 Process ↔ ROS service | #673 | §17、broker-plugin-abi.md §17 |
| 9 公式サイトのガイド | site#131 | §6、§7.4、§7.5、§9.2 |
| 10 サンプルとリリース | #674 | – |

## 16. 計画から変えたこと・細かく決めたこと

Step 8(#673)で決めたこと:

- **取り込んだ Process の戻り値は Response のレコード**(§17.2 の 4)。フィールドが 1 つでも開かない。`juiz idl import-ros2` が .srv から書く process の宣言と同じ形・同じ指紋にするため。
- **出すのは既定で conf に書いたものだけ**(`export_services: listed`、§17.3)。Topic と違い、service は呼ぶと Process が動くため。
- **自動の .srv は Request = 引数、Response = `result` 1 つ**(§17.4)。名前は Process の型の名前から作り、合わなければ直さずに出さない(§7.8 と同じ)。`juiz_idl::ros2::export_ros2_service` をブローカーと `juiz idl export-ros2 --services` で共有する。
- **失敗した呼び出しには応答を返さない**(§17.3)。ROS 2 の service に失敗を返す形が無いため(rclpy と同じ)。
- **型の無い引数は、Bool・Int・Float・String・Image なら決まった型として扱う**(broker-plugin-abi.md §17.2、`ArgumentManifest::effective_schema`)。Array・Object の型の無い引数と、型の無い戻り値を持つ Process は出さない。
- **`--from-system --services` は ROS 2 から取り込んだ Process(language `ros2`)と、image の引数・戻り値の Process を書かない**(§17.4)。

Step 7(#672)で決めたこと:

- **画像は ABI の新しい値の形(encoding 2、本体)で、複製せずに渡す**(broker-plugin-abi.md §16.11)。Step 0 で残した `juiz_topic_sample` の後ろに本体の説明 `body_desc` を足した。説明は large-data.md §3.4 のフレームの本体の説明と同じ形にし、ホストはフレームと同じ読み書きの道具(`juiz_sdk::frame`)を使う。issue の「境界でのコピーを増やさない口」はこれ。ホストからブローカーへは複製なし、ブローカーの中で DynamicData にするときに 1 回写す(rustorb-dds の `uint8[]` はバイト列のまま持つ、rustorb-dds #120)。
- **受け取れるかは両方が知らせる**(info と manifest の `topic_encodings`)。新しいブローカーを古い juiz で動かしたときは、画像を出さず、ROS の画像はレコードで取り込む(今までの振る舞い)。
- **`sensor_msgs/msg/Image` の取り込みは既定で `image` にした**(§7.10.2)。Step 4 ではレコード `ros2.sensor_msgs.msg.Image` で取り込んでいた。レコードに戻すのは対応表の `std_map: false`(juiz_std への置き換えをやめるのと同じ書き方)。`header` は捨てる。
- **BGR は RGB に並べ替える**(§7.10.2)。juiz の画像に BGR が無いため(large-data.md §3.4、#253 と同じ)。ROS の `bgr8` のカメラから受けるときだけ画素を写す。
- **CompressedImage と PointCloud2 は値で運ぶ**(§7.10.3)。新しい実装は .msg の同梱だけ。PointCloud2 の生バイトの道は §14 に残した。
- **conf に `topics[].frame_id` を足した**(§6)。juiz の画像には座標系が無いため。

Step 6(#671)で決めたこと:

- **取り込む Topic を後から足す口は、ホストへの知らせ `topic_imports_changed` にした**(broker-plugin-abi.md §16.10)。ホストは知らせを受けたら `topic_imports` を読み直し、まだ見ていない名前だけを取り込む。一覧から消えた Topic は取り込みをやめない(ブローカーは足すだけ)。Step 0 では「後から一覧が変わるときに知らせる口は `juiz_broker_server_host` の後ろに足す(Step 6 で決める)」としていた。
- **起動の時点で待たない**(§7.7)。サービスの応答を `server_start` の中で待つと、ROS 2 のノードが juiz より後に起動したときに取り込めないため、書き手が見えるまで待ち続ける。
- **書き手のノードは `ros_discovery_info` から引かず、書き手と同じ participant の型記述サービスを順に試す**(§7.7 の 4)。
- **`type` を省いても、.msg が手元にあり型ハッシュが合えば、それを使う**(§7.7 の 3)。
- **組み直した型の RIHS01 が書き手のものと同じことを確かめる**(§7.7 の 5)。記述から書く .msg の文が元と違っても(既定値の書き方など)、型として同じことを保つため。
- **`--from-node` でなく `juiz idl import-ros2 --from-system` にした**(§7.7)。`juiz` コマンドに DDS を持ち込まないため。型はブローカーが取り込んだ型を、動いている juiz の型の登録所から読む(export-ros2 の `--from-system` と同じ形)。
- **出す側の型記述サービスは既定で出す**(conf の `type_description_service`、既定 true)。§5.5・§14 で「型記述サービスは出さない」としていたのを変えた。ROS 2 の道具(`ros2 service call`)と、ほかの juiz の取り込み(§7.7 の取る側)が .msg なしで型を読めるため。
- **サービスの型(`type_description_interfaces`)の .msg・.srv は juiz_ros2_broker に同梱する**(§7.1 の標準メッセージと同じ扱い、NOTICE)。
- **DDS の TypeObject は使わない**(§7.7)。Jazzy の rmw_fastrtps_cpp・rmw_cyclonedds_cpp では、rclcpp・rclpy の書き手から TypeObject が取れなかった(2026-11-29 の CI)。調べるときは、juiz(rustorb-dds)の読み手が同じ topic にいないところで見る。rustorb-dds は自分の読み手の TypeInformation も出すので、それで型が組めてしまう。

Step 5(#670)で決めたこと:

- **`juiz idl export-ros2` の入力は .jidl・.avsc・.juizapp・動いている juiz の 4 つ**(§7.9)。.juizapp と動いている juiz は `juiz idl` だけが読む(`juiz-idl` は .jidl・.avsc だけ)。
- **標準メッセージと取り込んだ型は書かず依存にする**(§7.9)。ROS 2 の側にもとからあるパッケージを書き直すと、同じ名前のパッケージが 2 つになるため。
- **対応表は引数で書く**(`--map`・`--rename`・`--no-std-map`、§7.9)。juiz_idl に YAML を持ち込まないため。
- **`juiz_msgs/msg/Value` に `fingerprint` を足した**(§8.1)。Step 0 の案は `type_name`・`encoding`・`data` だった(issue の書き方)。同じ表示名で指紋の違う型を見分け、§8.3 で正しい型を引くため。
- **汎用の型で取り込んだ Topic は型なし**(§8.2)。Step 0 で「`type_name` で型を引けるときは型参照を付けてよい」としていたが、取り込む Topic の型は起動の時点で決める(`topic_imports`)ので、来る値の型は使えない。
- **`/juiz/get_schema` は名前を固定し、知らない型には答えない**(§8.3)。ノードごとの名前(`<node>/get_schema`)にすると、値を読む側が書き手のノードを調べなければならないため。
- **読み取りライブラリは juiz_msgs のパッケージに入れる**(§8.4)。Python は `juiz_value`(`juiz_msgs` は rosidl の作る Python のパッケージの名前なので使えない)、C++ は `juiz_msgs/value.hpp`。どちらも依存なし。C++ は JSON を読まない。

Step 4(#669)で変えたこと・決めたこと:

- **基本型の Topic は std_msgs のフィールド 1 つの型で出す**(§5.1・§7.1)。`boolean`・`int`・`long`・`float`・`double`・`string` の Topic は `std_msgs/msg/Bool`・`Int32`・`Int64`・`Float32`・`Float64`・`String` に、enum の Topic は `std_msgs/msg/String` にして、値をその `data` に入れる。§7.1 はレコードの型だけを書いていたが、demo の talker / listener(`/chatter`)とそのまま通じるようにした。取り込みは §7.2 のまま(`std_msgs/msg/String` は `ros2.std_msgs.msg.String { data }` のレコード)。
- **値がレコードでなく、ROS の型のフィールドが 1 つだけなら、そのフィールドに入れる**(§7.3)。上の基本型と、次の `type` で使う。取り込みで juiz の型がレコードでないときも、1 つのフィールドを開く。
- **出す Topic にも `topics[].type` を書ける**(§6)。書けば、その ROS の型で出す(.msg が要る。値はフィールド名で対応させる)。`direction: both` の Topic の型をそろえるのに使う。
- **対応表で `juiz` と `ros` を両方書き、ROS の型の .msg が見つからないときは、名前だけ変える**(§7.4)。Step 0 では「出さず warn」としていたが、§7.4 の例の「独自型の ROS の名前を変える」と同じ書き方なので、.msg があれば対応(文を作らない)、無ければ juiz の型から §7.1 の規則で文を作ってその名前で出す(info のログ)。
- **対応表で ROS の型を juiz の型に取り込むのは、juiz の型が juiz_std の型のときだけ**(§7.4)。ブローカーは juiz の型の登録所を持たないので、ほかの juiz の型の schema を知らない。それ以外は warn のログを出し、.msg から作った型(`ros2.*`)で取り込む。
- **指紋を書いた対応表の項目(`juiz: X@sha256:…`)は、Topic の型の中の X の指紋が同じときだけ使う**(違えば warn のログ、規則の名前に戻る)。
- **書き出す .msg に既定値を書かない**(§7.1)。RIHS01 に入らず、値はブローカーが juiz の既定値で埋めてから書くため。enum の記号の定数は `<フィールド名>_<記号>` を大文字にした名前(`string MODE_RUN="RUN"`)。ROS の定数名の規則に合わない記号は定数にしない。取り込んだ型の定数(`juiz.constants`)は書き戻す。
- **juiz_idl の API**(§7.1・§7.2): `juiz_idl::ros2::export_ros2(&DataType, &Ros2ExportOptions { std_map, names, renames })` が `Ros2Export { ros_type, messages: [Ros2Message { ros_type, juiz_type, text }] }`(参照される型が先)を返す。`names` は文を作らない対応、`renames` は名前だけ変える対応。取り込みは `juiz_idl::ros2::import_message("<pkg>/msg/<Name>", &Ros2ImportOptions)`(`import_ros2` で書き出した .jidl を読んだ型と同じ指紋)。`Ros2ImportOptions` に、ファイルの無いメッセージの文 `texts` と、型ごとに juiz_std へ置き換えない `no_std_map` を足した。ブローカーは juiz_idl を juiz の git の依存(juiz_sdk と同じ rev)にする。§11 は crates.io の版でよいとしていたが、export_ros2 が次の版まで crates.io に無いため(次の版の後に crates.io にしてよい)。
- **`export: typed` でも、`direction: from_ros` の項目の Topic は出さない**(§5.1)。
- **conf の `topics[].juiz` は Topic の完全な名前(ネームスペース付き)と比べる**(§5.3)。
- **自分の participant の書いた標本は、書き手の GUID の participant の部分(prefix)で見分ける**(§9.1)。conf を使わずに作った System などで `system_uuid` が無いときは、印を `juiz=-;` にする(§9.2)。
- **ROS → juiz の NaN・無限大は `"NaN"`・`"Infinity"`・`"-Infinity"` で渡す**(§7.3、datatype.md §4、#683)。`sensor_msgs/msg/LaserScan` の `ranges` の `inf`(届かない)もそのまま届く。juiz → ROS でもこの 3 つの文字列を NaN・無限大にする。
- **QoS の不一致は、DataWriter・DataReader の incompatible QoS の状態で見て、Topic ごとに 1 回 warn**(§5.4)。
- **ROS 2 との確認**(§11): ros:jazzy のコンテナのジョブ(juiz_ros2_broker の `.github/workflows/ros2.yml`、`scripts/ros2-interop.sh`)で、Fast DDS と Cyclone DDS それぞれについて、`ros2 topic echo`・`ros2 topic pub`・demo_nodes_cpp の talker / listener と、`std_msgs/msg/String`・`geometry_msgs/msg/Twist`・独自型(`acme.robot.Status` → `acme_robot_msgs/msg/Status`)を両向きに確かめる。独自型は書き出した .msg を colcon でビルドしたパッケージで読み、`ros2 topic info -v` で juiz の書き手と ROS 2 の読み手の型ハッシュが同じことも見る(Step 5 の確かめの先取り)。USER_DATA の `juiz=…;` を ROS 2 の rmw が気にしないこと(§9.2)は、これらが通ることで確かめる。
- **同梱する標準メッセージ**(§7.1): `builtin_interfaces`(Time・Duration)、`std_msgs`(Header と、上の基本型の 6 つ)、`geometry_msgs`(Point・Vector3・Quaternion・Pose・Twist・PoseStamped・Transform・TransformStamped)、`sensor_msgs`(Imu・LaserScan・Range)。ROS 2 Jazzy のファイルをそのまま `ros2_msgs/` に置き、ライブラリに埋め込む。

Step 3(#668)で変えたこと・決めたこと:

- **rustorb-dds-ros2 も使う**(§11)。participant を Step 3 から `RosParticipant` で作り(§4.4)、Step 4 で同じ participant に Topic の層を載せるため。rustorb-dds-ros2 と、それが使う rustorb-dds 本体の追加(発見した書き手の USER_DATA を引く口)は 0.4.0 で crates.io に出たので、両方を 0.4.0 にする(最初の PR では出る前だったので git の依存にしていた)。
- **ENTITY_NAME は付けない**(§4.4)。rustorb-dds の `ParticipantConfig` に参加者の名前の口が無い。要るときは rustorb-dds に頼む。
- **発見の範囲は ROS 2 の環境変数**(§4.4)。テストと CI(とくに macOS のランナー)ではループバックだけにしないと発見が通らないことがある(rustorb-dds の試験と同じ)。conf のキーにしなかったのは、participant をドメインごとに共有するため。
- **`ros2` だけの名前は自動の名前にする**(§3)。conf に `name` が無いとき、ホストは `default_port` の無いブローカーに仮の名前 `ros2` を入れて `server_start` を呼ぶので、プラグインからは「書いていない」と見分けられない。
- **クライアントは要求のたびに相手が見えているかを見る**(§4.3)。見えていなければ `connect_timeout_ms` まで待つ。最初の要求だけでなく、サーバーが起動し直したときも、見える前に書いた要求は(VOLATILE なので)届かないため。
- **2 つ目の応答は、最初の応答を受け取った時点で来ていたものだけを見る**(§4.3)。後から来たものは rustorb-dds の Requester に残る(同じ instance のサーバーが 2 つあるのは誤りなので、警告で知らせることを優先した)。

Step 2(#667)で変えたこと:

- **conf の相対パスはブローカーが `conf_dir` から解決する**(§6)。Step 0 では「ホストが絶対パスにする」としていたが、ホストは `ros2:` のどのキーがパスかを知らないので、ホストは `conf_dir` を渡すだけにした(broker-plugin-abi.md §16.9)。

Step 0(#665)で決めたこと:

- **ID は `ros2://<instance>:<domain_id>`。** DDS にはホスト・ポートが無いので、qmp・Zenoh の `<host>:<port>` の代わりにインスタンス名とドメインにした。juiz 同士の要求のトピックをインスタンスごとに分け(§4.1)、同じドメインに juiz がいくつあっても誤配しないようにした。
- **出す Topic は、ホストが「その System の Process が publish する Topic」を全部渡し、ブローカーが conf で選ぶ。** ROS の知識をホストに持たせないため(§2 の 1)。出さないときは null のハンドルを返す。
- **取り込む Topic は、ブローカーが一覧(`topic_imports`)で知らせ、ホストが Topic を作る。** 計画では「ROS 発の topic は conf に並べたものだけ」としていた。subscribe する Process が無くても Topic と型が見える(type/list・管理画面)ようにするため、ホストがブローカーから一覧をもらう形にした。
- **二重配送は「書くのは値を作った System だけ」と「juiz の印のある書き手は既定で取り込まない」の 2 つで防ぐ**(§9.2)。計画では扱いを Step 0 で決めるとしていた。
- **.msg の読み方は 2 か所。** ROS の型の記述(DynamicType・RIHS01)は rustorb-dds の ROS 2 層、juiz の schema は juiz_idl。計画 §8 の 3 で「juiz_idl か rustorb-idl か」としていたもの。juiz の schema は `juiz idl import-ros2` と同じ指紋でなければならず、RIHS01 は ROS 2 の元の型(`int32 sec` など、juiz に寄せる前の型)から計算しなければならないので、両方を 1 か所にまとめられない。値はフィールド名で対応させる(§7.2)。
- **juiz の schema → ROS の型の記述は juiz_idl に置く**(`juiz_idl::ros2::export`)。ブローカーと `juiz idl export-ros2` で同じものを使い、RIHS01 を合わせるため(§7.1)。
- **標準メッセージの .msg はブローカーに同梱する。** datatype.md §25.1 は「juiz-idl に ROS 2 の標準メッセージを同梱しない」としているが、ブローカーは ROS 2 を入れない機械でも juiz_std の型を標準メッセージとして出すので、§25.2 の表にある分だけ juiz_ros2_broker に入れる(§7.1)。
- **enum は ROS の `string`、`T?` は `T[<=1]`、`map`・`any` は出さない**(§7.1)。ROS 2 のメッセージに列挙・省略可能・辞書が無いため。
- **型名が ROS の規則に合わないときは自動で直さず、対応表で書いてもらう**(§7.8)。

## 17. ROS 2 の service と Process(Step 8、#673)

broker-plugin-abi.md §17 の Process の口で、ROS 2 の service を juiz の Process として呼び、juiz の Process を ROS 2 の service として出す。action・parameter は範囲外(§14)。

### 17.1 conf

```yaml
ros2:                            # §6 の brokers[] の ros2: の中
  export_services: listed        # typed / listed / none(既定 listed、§17.3)
  services:
    - ros_name: /add_two_ints    # ROS 2 の service を juiz の Process にする
      direction: from_ros
      type: example_interfaces/srv/AddTwoInts   # 必須
      juiz: ros/add_two_ints     # 作る Process の名前。省略時は ROS 名から頭の / を除いたもの
      timeout_ms: 10000          # 応答の待ち時間。省略時はブローカーの timeout_ms
    - juiz: math/add             # juiz の Process を ROS 2 の service にする
      direction: to_ros
      ros_name: /juiz/add        # 省略時は §5.3 の規則(ros_namespace + Process の名前)
      type: example_interfaces/srv/AddTwoInts   # 省略時は Process の型から作る(§17.4)
```

- `direction` は `from_ros` / `to_ros` / `none`(`export_services: typed` のときに出さないために書く)。Topic の `both` は無い(エラー)。
- `from_ros` の `type` は必須(サービスの型を ROS 2 の型記述サービスから取ることは §14 に残した)。.srv の探し方は .msg と同じ(§7.6。`<dir>/<package>/srv/<Name>.srv`)。
- `services` に同じ juiz の名前・同じ ROS 名を 2 度書いたらエラー(サーバーが起動しない)。Topic と service で同じ ROS 名を使ってよい(DDS の topic の名前が違う)。
- 知らないキーは warn のログに出して無視する(§6)。

### 17.2 取り込む(ROS → juiz)

1. ブローカーは `server_start` の中で、conf の `from_ros` の項目ごとに .srv から ROS の型(Request・Response)と juiz の型を作り、`service_imports` の一覧にする。型が作れない項目は一覧に入れず、warn のログを出す(ほかの項目は取り込む)。
2. Process の名前は `juiz`(省略時は ROS 名から頭の `/` を除いたもの)、型の名前は `ros2.<package>.srv.<Name>`。
3. 引数は Request のフィールドを順に並べたもの。引数の名前はフィールドの名前(対応表のフィールド名の付け替え、§7.4 を当てたもの)、型は §7.2 の規則でフィールドの型から作った juiz の型、既定値は .srv の既定値(無ければその型の 0 の値)。
4. 戻り値は Response のレコード `ros2.<package>.srv.<Name>_Response`(フィールドが 1 つでも開かない)。`juiz idl import-ros2` が .srv から書く process の宣言(datatype.md §25)と同じ形・同じ指紋にするため。
5. Process を呼ぶと、ブローカーは引数の辞書を §7.3 の規則で Request にし、サービスの server を `connect_timeout_ms` まで待ってから要求を送り、`timeout_ms` まで応答を待つ。server が見つからなければ `JUIZ_BROKER_UNAVAILABLE`(`ros2: service /add_two_ints is not available`)、応答が来なければ `JUIZ_BROKER_TIMEOUT`(`ros2: service /add_two_ints: no response within <ms> ms`)。引数が変換できない(§7.3)ときは `JUIZ_BROKER_ERROR` と理由。どれも Process の呼び出しのエラーになる。
6. 要求は呼び出しのたびに 1 つ送り、送り直さない。同じ Process を並行に呼んでよい(要求の SampleIdentity で応答を見分ける)。

### 17.3 出す(juiz → ROS)

出す Process の決まり方(conf の `export_services`):

| `export_services` | 出す Process |
|---|---|
| `listed`(既定) | conf の `services` に `to_ros` で書いたものだけ |
| `typed` | 引数と戻り値がすべて型付き(`any`・`image` を含まない)の Process 全部。`direction: none` と `from_ros` の項目の名前を除く |
| `none` | 出さない |

- 既定を `listed` にしたのは、Topic と違い service は呼ぶと Process が動く(副作用がある)ので、外から呼べるものを明示して選ぶため。
- conf の `juiz` は Process の完全な名前(ネームスペース付き、Container の Process はその名前)と比べる。
- ROS 名は `ros_name`、無ければ §5.3 の規則で `ros_namespace` + Process の名前から作る。2 つの Process が同じ ROS 名になったら、後から来たものを出さずにエラーのログを出す。
- 型が組めない(§17.4)Process は出さず、warn のログに理由を出す。`typed` で選んだ Process が組めないときは debug のログ(数が多くなるため)。
- 要求が来たら、ブローカーは Request を §7.3 の規則で引数の辞書にして Process を呼び(broker-plugin-abi.md §17.4 の `call`)、戻り値を Response にして応答を返す。サービスごとに 1 つのスレッドで、要求を順に処理する(rclcpp・rclpy の single threaded executor と同じ)。
- Process の呼び出しが失敗したとき、戻り値が Response にできないときは、応答を返さない(rclpy の server が例外のときと同じ。呼んだ側は待ち時間切れになる)。サービスごとに最初の 1 回は warn、以後は debug のログ。
- `ros2 service list` に出る(DDS の topic `rq/<name>Request`・`rr/<name>Reply` から)。ブローカーのノードの `ros_discovery_info` には載せない(`ros2 node info` のノードの service に並ばない。型記述サービス §7.7 と同じ。rustorb-dds-ros2 の `Node` に、自分で作った Replier の endpoint を足す口が無いため、§13 の 10)。QoS は ROS 2 の services の既定(RELIABLE・VOLATILE・KEEP_LAST 10)。

### 17.4 出すときのサービスの型

- `type` を書いたら、その .srv の型で出す。引数は Request のフィールドと名前(対応表の付け替えを当てたもの)で対応させ、Request に無い引数は Process の既定値になる(引数に無い Request のフィールドは捨てる)。戻り値は §7.3 で Response にする(レコードならフィールド名で、レコードでなく Response のフィールドが 1 つならそのフィールドに入れる)。
- `type` を書かなければ、Process の型から .srv を作る。
  - 型の名前: Process の型の名前 `t` を `.` で分け、最後の部分を CamelCase にしたもの(`_`・`-` で区切り、各部分の頭を大文字に)を `<Name>` にする。前の部分があれば `_` でつないで `_msgs` を付けたものを、無ければ `juiz_srvs` をパッケージにする(`acme.robot.move_to` → `acme_robot_msgs/srv/MoveTo`、`add` → `juiz_srvs/srv/Add`)。§7.8 の型の名前の規則と同じく、ROS の規則に合わないときは自動で直さず、出さない(`type` を書くか、Process の型の名前を変える)。
  - Request: 引数を順に、引数の名前のフィールドにする。型は §7.1 で引数の型から作る(レコードの型は §7.1・§7.8 のメッセージになる)。引数の名前が ROS のフィールド名の規則に合わないときは出さない。
  - Response: フィールド `result` 1 つ。型は §7.1 で戻り値の型から作る。
  - 書き出す .srv にも既定値を書かない(§16 の Step 4 の「.msg に既定値を書かない」と同じ)。
- `juiz idl export-ros2 --services` で、.jidl の process・container_process の宣言(`--from-system` なら動いている juiz の Process・ContainerProcess の型、同じ型は 1 つ)の .srv を、この規則で書き出せる(§7.9 のパッケージに `srv/` を足し、CMakeLists.txt の `rosidl_generate_interfaces` に並べる)。型の決まらない Process、ROS 2 から取り込んだ Process(language `ros2`)は書かずに知らせる。ROS 2 側で `ros2 service call` するには、そのパッケージを colcon でビルドしておく(独自型の .msg と同じ)。

### 17.5 二重配送と輪

- ブローカーが取り込んだ Process は、同じブローカーには出さない(ホストが渡さない、broker-plugin-abi.md §17.4 の出すの 1)。
- ほかの juiz が出した ROS 2 の service を取り込むことはできる(ROS 2 の service に juiz の印は無い。Topic の §9.2 の 2 は当てない)。同じ網の juiz の Process は juiz 同士の通り道(§4)で呼べるので、そちらを使う(ガイドに書く)。

### 17.6 試験

- 本体の CI(ROS 2 を使わない): `tests/broker/ros_service.rs`。ブローカーの出した service を rustorb-dds の Requester から呼ぶ、rustorb-dds の Replier を conf の `from_ros` で取り込んで juiz から呼ぶ、同じブローカーが出した service を別の名前で `from_ros` で取り込んで呼ぶ、の 3 つ(ポート 8709〜8711)。
- ROS 2 の CI(ros:jazzy、Fast DDS と Cyclone DDS): demo_nodes_cpp の `add_two_ints_server` を取り込んで juiz から呼ぶ、juiz の Process を `example_interfaces/srv/AddTwoInts` で出して `add_two_ints_client` と `ros2 service call` から呼ぶ、独自の service(`juiz idl export-ros2 --services` で書いた .srv を colcon でビルドしたもの)を `ros2 service call` で呼ぶ。Cyclone DDS の要求のヘッダ(Fast DDS と違う形の要求の印)は rustorb-dds の DDS-RPC が両方読む(§13)。
