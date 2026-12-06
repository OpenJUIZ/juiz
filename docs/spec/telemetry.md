# OpenTelemetry(トレース・メトリクス・ログ)仕様

- 状態: 確定(OpenTelemetry Step 0、issue #710、2026-12-01)
- 親 issue: #709。計画と経緯はプロジェクトの計画書 opentelemetry-plan.md(2026-11-30 確定、Q1〜Q6 は案どおり、Q3 は gRPC 既定)にある
- 関連: [large-data.md](large-data.md) §3.2(JZF1 フレームのヘッダ)、[broker-plugin-abi.md](broker-plugin-abi.md)(C ABI ブローカー。この仕様では変えない)、[ros2-broker.md](ros2-broker.md)(ROS 2 の先へは運ばない)、[naming.md](naming.md) §10(`option` の下の表の扱い)
- この文書は Step 1〜8(#711〜#718)の実装の基準になる。実装で仕様を変えるときは、同じ PR でこの文書を直す
- 「しなければならない」「エラーにする」は必須の規則、「してよい」は任意を表す

## 1. 目的と範囲

juiz の System が「どの呼び出しが、どの System・どのブローカーを通って、どこで時間を使ったか」を、OpenTelemetry(OTel)に対応した道具(Jaeger・Grafana Tempo・Prometheus など)で見られるようにする。

| 信号 | 中身 | Step |
| --- | --- | --- |
| トレース | Process の call / invoke / execute、Connection の push・pull、Topic の publish → 受け手、ブローカー越しの呼び出しを span にし、System をまたいで 1 本のトレースにつなぐ(§6・§7) | 1〜4 |
| メトリクス | Process の呼び出しの時間と回数、EC の周期・遅れ・超過、ブローカーの要求とフレームの大きさ、Topic の push の失敗(§8) | 5 |
| ログ | 今の `log` のログを OTel のログにも流し、その時の trace_id・span_id を付ける(§9) | 6 |

- 送り先は OTLP の collector(または OTLP を直接受ける Jaeger など)。juiz は collector を同梱しない(§14)。
- 使わない人の負担は増やさない。feature を入れないビルドは依存もコードも増えない(§3)。feature を入れても、conf で有効にするまで何もしない(§4)。
- OTel のどの信号も、送れなくても System の動きを変えてはならない。exporter の失敗で Process の呼び出しや EC が止まったり、エラーを返したりしてはならない(§10.3)。

## 2. 用語

| 用語 | 意味 |
| --- | --- |
| span | 1 つの処理の始まりと終わり、属性、親を持つ記録。OTel の Span |
| トレース | 根の span から親子でつながった span の木。trace_id で見分ける |
| 文脈(Context) | 今の span の trace_id・span_id・サンプルするかの印。W3C Trace Context の `traceparent` / `tracestate` で運ぶ(§7) |
| span link | 親子ではないが関係のある span へのつながり。Topic の publish と受け手の処理(§6.4)に使う |
| exporter | span・メトリクス・ログを collector に送る部品。OTLP の gRPC か HTTP/protobuf(§3) |
| 薄い口 | `juiz_core::telemetry` の関数。差し込む側はここだけを呼び、feature の有無を知らない(§3.2) |

## 3. ビルドの feature と依存

### 3.1 feature

juiz_core に 2 つの feature を足す。どちらも既定はオフ。

| feature | 入るもの | exporter |
| --- | --- | --- |
| `otel` | `opentelemetry`・`opentelemetry_sdk`・`opentelemetry-otlp`(`grpc-tonic`)・`opentelemetry-appender-log` | OTLP/gRPC(tonic) |
| `otel-http` | `otel` のすべて + `opentelemetry-otlp` の `http-proto` と `hyper-client` | OTLP/gRPC と OTLP/HTTP(protobuf) |

- `otel-http` は `otel` を含む。`otel-http` だけを書いても gRPC は使える。
- 既定の送り方は gRPC(2026-11-30 ユーザー決定)。juiz の依存にすでに hyper 1・h2・tower・tokio があり、prost は HTTP でも入るので、gRPC で新たに増えるのは実質 tonic だけ。
- OTLP/HTTP のクライアントは自分で書かない。opentelemetry-otlp の `hyper-client` で、juiz にある hyper 1 を使って送る。reqwest の 2 つ目の版が入らないことを Step 1 で確かめる。入るなら、`otel-http` のときだけ重複を受け入れ、Step 1 の PR に書く。
- 版は 2026-11-30 時点の `opentelemetry*` 0.33 系(MSRV 1.75)。1.0 前で API が変わりうるので、版はワークスペースの `Cargo.toml` で 1 か所にそろえる。
- juiz_app(`juiz` コマンド)・juiz の Python の wheel(juiz-cli)にも同じ名前の feature を通す。
- 依存は使う Step で足す。Step 1(#711)で入れたのは `opentelemetry`・`opentelemetry_sdk`・`opentelemetry-otlp` の `trace` だけ。Step 5(#715)で 3 つに `metrics` の feature を足した(新しいクレートは増えない)。Step 6(#716)で 3 つに `logs` の feature を足し、`opentelemetry-appender-log`(`default-features = false`)を足した(増えたクレートはこの 1 つだけ)。
- 増える依存(Step 1、`cargo tree -e normal`): `otel` で 23 クレート(opentelemetry 3 つと opentelemetry-proto、tonic 3 つ、prost 3 つ、rand 0.9 とその仲間、thiserror 2 など)。`otel-http` は、さらに `opentelemetry-http` の 1 つだけ。hyper・h2・tower・tokio は juiz にあるものを使い、reqwest の 2 つ目の版は入らない。

### 3.2 薄い口 `juiz_core::telemetry`

- 差し込む側(Process・Connection・Topic・EC・ブローカー)は `#[cfg(feature = "otel")]` を書かない。`juiz_core::telemetry` の関数と型だけを使う。
- feature `otel` が無いビルドでは、`telemetry` の関数は何もせず、型は中身の無い型(大きさ 0)にする。呼び出しの道筋に割り当てや時刻の読み取りを足してはならない。
- feature があっても有効にしていない(§4 の `enable: false`)ときは、OTel の既定の何もしない provider のまま。span を作る呼び出しは OTel API の非記録の span を返すだけにする。
- 文脈の運び出し・運び入れ(§7)も薄い口で行う。Step 3 で、ヘッダの型に縛られない形(読む関数・書く関数を渡す)に決めた(下の表)。Step 4 で、JZF1 フレームへの載せ方をその上に作った(`brokers::frame` の関数、下の表)。
- Step 1 で決めた口(`juiz_core::telemetry`):

  | 口 | 中身 |
  | --- | --- |
  | `init(&manifest, uuid)` / `shutdown()` | §4.6 の初期化と終了。`System::setup` の初めと `System` を止めるときに呼ぶ |
  | `telemetry_conf` / `resolve` / `set_enable_option` / `set_endpoint_option` | §4 の conf・環境変数・引数の読み方 |
  | `ProcessSpanInfo::new(&manifest, &id)` | Process ごとに 1 度だけ span の名前と属性を作っておく(呼び出しのたびに文字列を組み立てない) |
  | `process_span(&info, ProcessOperation)` | §6.2 の span を始める。戻り値を落とすと閉じる。`record(&result)` で失敗を書く |
  | `ProcessSpanInfo::mark(ProcessMark)` | `memo_hit`・`skipped`・`output_none` を今の span に足す |
  | `ec_scope()` | 持っている間、そのスレッドで Process の span を作らない(EC の下。Step 5 からは、EC の周期の span の中では作る。§6.5) |
  | `install_tracer_provider` / `uninstall_tracer_provider` | テスト・ベンチマークで provider を直接渡す口(§4.6、feature `otel` のときだけ) |

- Step 2(#712)で足した口:

  | 口 | 中身 |
  | --- | --- |
  | `ConnectionSpanInfo::new(&profile)` | Connection ごとに 1 度だけ span の名前と属性を作っておく(§6.3) |
  | `connection_span(&info, ConnectionOperation)` | §6.3 の span を始める。Topic の前後の接続では §6.4 の扱いをする。`record(&result)` で失敗、`case_unmatched()` で `case_matched = false` を書く |
  | `ProcessSpanInfo::new_topic(名前)` | Topic の Process の span を `topic.publish` / `topic.receive` にする(§6.4) |
  | `topic_receive()` | 持っている間に始まる Topic の span を `topic.receive` にする(ほかの System・juiz の外から届いた値) |
  | `topic_forwarded()` / `topic_event(TopicEvent, 転送先)` | Topic の関数の中から、ほかの System・juiz の外へ送った数と、push の失敗・転送先を外したことを span に書く |
  | `TraceContext::current()` / `TraceContext::attach()` | スレッドをまたいで文脈を運ぶ(§7.6)。feature が無ければ大きさ 0 |

- Step 3(#713)で足した口:

  | 口 | 中身 |
  | --- | --- |
  | `BrokerMethod` / `BrokerRequest` | ブローカー越しの要求の CRUD の別・ブローカーの種類・`class_name`・`function_name`・`identifier`(§6.6 の span の名前と属性の元) |
  | `broker_client_span(&req, server)` | 呼ぶ側(BrokerProxy)の CLIENT span を始める(§6.6)。`server` はつなぎ先の住所とポート |
  | `broker_server_span(&req, known, remote)` | 受ける側の SERVER span を始める(§6.6)。`remote` を親にし、空なら新しい根。`known` は振り分けの表にある名前か(無ければ `_OTHER`) |
  | `BrokerSpan::inject(\|名前, 値\|)` / `BrokerSpan::record(&result)` | span の文脈を `traceparent`・`tracestate` にして渡す(§7.1)/ 失敗を書く |
  | `TraceContext::extract(\|名前\| 値)` | 要求の `traceparent`・`tracestate` を読む(§7.1)。無い・壊れている・有効にしていないときは空 |
  | `CRUDDispatcher::server_span(...)` | 振り分けの表で `known` を決めて `broker_server_span` を呼ぶ(ブローカーの受け口はこれを使う) |

- Step 4(#714)で足した口:

  | 口 | 中身 |
  | --- | --- |
  | `BrokerMethod::from_name(名前)` | `param` の `method_name`(大文字・小文字は問わない)から CRUD の別を得る。知らない名前なら None |
  | `brokers::frame::set_frame_trace(&mut frame, &span)` | 要求のフレームのヘッダに `trace` を書く(§7.3)。要求でなければ何もしない。span が無ければ書かない |
  | `brokers::frame::frame_trace(&span)` | 上の中身。`tracestate` が空か 512 文字を超えたら落とす |
  | `brokers::frame::remote_trace_context(&header)` | 届いたフレームの `trace` を読む(§7.3)。要求でない・無い・壊れている・有効にしていないときは空 |
  | `CRUDDispatcher::on_traced_request(type, cm, peer, remote, localize)` | フレームで届いた要求を SERVER span の中で振り分ける(IPC・C ABI の受け口が使う)。`localize`(自分宛ての識別子を直す)の前に span を始め、`juiz.target.id` には届いたままの識別子を書く(HTTP と同じ) |

- Step 5(#715)で足した口:

  | 口 | 中身 |
  | --- | --- |
  | `ec_cycle_observer(ec_id, type_name, name)` / `EcCycleObserver` / `EcSchedule` | EC の 1 周期を囲む口(§6.5)。`ExecutionContextHolder` が作って `ExecutionContextCore::set_cycle_observer` で置き、`svc` が周期ごとに `cycle` を呼ぶ。feature が無ければ None で、周期に何も足さない |
  | `ExecutionContextCore::svc_scheduled(予定の時刻, 周期)` | 周期を持つ EC(timer_ec)が `svc` の代わりに呼ぶ。遅れと超過を測るため。`svc` は予定を持たない EC(main_loop_ec・one_shot_ec)用 |
  | `frame_size(broker_type, BrokerSide, FrameDirection, bytes)` / `brokers::frame::{read_frame_measured, write_frame_measured}` | JZF1 フレームの大きさ(§8.2)。IPC・C ABI の読み書きの口はこれを使う |
  | `shm_bytes(broker_type, bytes)` | 共有メモリで渡した本体のバイト数(§8.2)。IPC の BrokerProxy が送るときに数える |
  | `topic_event(TopicEvent, Topic の名前, 転送先)` | Step 2 の口に Topic の名前を足した(§8.2 の属性に使う) |
  | `install_meter_provider` / `uninstall_meter_provider` / `set_ec_spans` / `JuizSampler` / `EcSpanProcessor` | テスト・ベンチマークで provider を直接渡す口(feature `otel` のときだけ)。トレースの provider は `JuizSampler` と `EcSpanProcessor` で包むと、§6.5 の `overrun` が本番と同じに動く |

  - `process_span`・`broker_client_span`・`broker_server_span` は、メトリクス(§8.2 の時間)も測る。トレースを作らないとき(`traces: false`、`ec_spans: off` の EC の下)もメトリクスだけは取る。
  - `ExecutionContextCore` に口のフィールドを 1 つ足したので、EC のプラグイン(ecs/timer_ec など)はこの版の juiz_core でビルドし直す(EC のプラグインは Rust の ABI で型を渡すので、もともと同じ版でビルドする決まり)。口は trait object なので、feature `otel` の無いプラグインでも形は変わらず、プラグインの中から呼んでもホストのコードが動く。

- Step 6(#716)で足した口:

  | 口 | 中身 |
  | --- | --- |
  | `JuizLogger` / `init_logger()` | juiz の大域のロガー(§9)。env_logger に書き、ログを流しているときは OTel にも流す。juiz_app は `env_logger::try_init` の代わりに `init_logger` を呼ぶ。feature によらずある |
  | `install_logger_provider(&provider)` / `uninstall_logger_provider()` / `logging_on()` | テストで provider を直接渡す口と、今流しているか(feature `otel` のときだけ) |

- Step 8(#718)で足した口:

  | 口 | 中身 |
  | --- | --- |
  | `TraceContext::inject(\|名前, 値\|)` | 文脈の span を `traceparent`・`tracestate` にして渡す(§7.1)。言語の SDK の中へ渡すとき(§6.7)に使う。空・span が無いときは何も渡さない。`ec_spans: overrun` の周期の中ではサンプルしない印にする。feature が無ければ何もしない |
  | `plugin::python` の `with_trace_context` / `flush_python_telemetry` | Python の関数を呼ぶ間だけ文脈を opentelemetry-python に attach する / 止めるときに Python の provider を flush する(§6.7)。juiz_core の中だけで使う |

- feature があって有効にしていないときは、OTel の provider を見に行く前に、juiz の持つ印(atomic な bool 1 つ)で戻る。§10.1 の「測ってわからない程度」をこれで満たす。

### 3.3 配布

- リリースのバイナリ(juiz_app)と pip の juiz-cli は feature `otel` を入れてビルドする(Q2)。conf で `enable: true` にするまで何もしない。
- `otel-http` は配布物に入れない(必要な人はソースからビルドする)。Step 1 で測った大きさの増え方を見て、Step 7 で見直してよい。
- feature を入れたことによるバイナリの大きさ・ビルド時間・`process call` 1 回あたりの増え方(有効・無効、サンプルする・しない)は Step 1 で測り、その PR に書く。

Step 7(#717)で決めたこと:

- `cargo install juiz_app` で入る `juiz` を「リリースのバイナリ」とみなし、juiz_app の既定の feature に `otel` を足した。外すときは `--no-default-features` で他の feature を並べる。
- pip の juiz-cli は、`juiz-wheels.yml` の maturin に `--features naming-mdns,otel` を渡す。スモークテスト(`bindings/juiz_py/tests/smoke_test.py` の `check_otel`)で `--otel` で起動し、exporter を作ったログ(`OpenTelemetry traces, metrics sent to ...`)が出ること、feature が無い警告が出ないことを確かめる。collector は立てない。
- `otel-http` は Step 1 の測定(増えるクレートは `opentelemetry-http` 1 つ)を見ても入れない。OTLP/HTTP しか受けない collector は少なく、gRPC で足りるため。必要な人はソースからビルドする。
- ワークスペースをまとめてビルドすると(`scripts/test.sh`)feature の統合で juiz_core にも `otel` が入る。feature が無いときのテストは `scripts/test-otel.sh` の初めに `-p juiz_core` だけで回す。
- 大きさ・ビルド時間は Step 1 の測定のまま(`juiz` が +1.8 MB・+4%、ビルド時間は差が見えない)。
- 公式サイトの手順は openjuiz.github.io の「OpenTelemetry で見る」(guides/opentelemetry)。docker compose で OTel Collector・Jaeger・Prometheus を立てる例を載せた(collector・Jaeger は同梱しない、§14)。手で確かめた画面の写しは PR に付けた。

## 4. 有効にする方法

### 4.1 conf

```yaml
option:
  telemetry:
    enable: true                      # 既定 false
    protocol: grpc                    # grpc(既定)か http/protobuf
    endpoint: http://localhost:4317   # 既定は下の §4.3
    service_name: robot0              # 既定は System の名前、無ければ "juiz"
    traces: true                      # 既定 true
    metrics: true                     # 既定 true
    logs: false                       # 既定 false
    sample_ratio: 1.0                 # 既定 1.0。根の span をサンプルする割合
    ec_spans: overrun                 # off / overrun(既定) / all
```

| キー | 型 | 既定 | 中身 |
| --- | --- | --- | --- |
| `enable` | bool | `false` | OTel を有効にする。`false` のとき他のキーは読むだけで何もしない |
| `protocol` | string | `grpc` | `grpc` か `http/protobuf`(OTel の `OTEL_EXPORTER_OTLP_PROTOCOL` と同じ綴り)。`http/protobuf` は feature `otel-http` が要る(§4.4) |
| `endpoint` | string | §4.3 | OTLP の送り先。gRPC は `http://host:4317` の形、HTTP は基の URL(`http://host:4318`)で、信号ごとの道(`/v1/traces` など)は juiz が足す |
| `service_name` | string | System の名前 | Resource の `service.name`(§5) |
| `traces` / `metrics` / `logs` | bool | `true` / `true` / `false` | 信号ごとの有効・無効。ログは量が多いので既定オフ |
| `sample_ratio` | number | `1.0` | 0.0〜1.0。範囲の外はエラー(§4.5)。親のある span は親に従う(ParentBased + TraceIdRatioBased) |
| `ec_spans` | string | `overrun` | EC の周期の span(§6.5)。`off` / `overrun` / `all` |

- `option.telemetry` の知らないキーは、警告をログに出して無視する(naming.md §10 の `option.naming`、#401 の Process の知らないキーと同じ扱い)。
- `option.telemetry` が無いのは `enable: false` と同じ。
- 決めた値は `system/profile` の `option.telemetry` に出す(endpoint を含む。秘密は載せない決まりなので、ヘッダの認証情報は conf に書かせない。§4.3)。

### 4.2 コマンドの引数

| 引数 | 効き目 | 対象 |
| --- | --- | --- |
| `--otel` | `enable: true` | `juiz -f`、`juiz run` |
| `--otel-endpoint <URL>` | `endpoint` | `juiz -f`、`juiz run` |

- 引数は conf より優先する(naming.md §10 の `--advertise` と同じ)。
- `--otel` だけを書いたときは、他のキーは conf・環境変数・既定値で決まる。

### 4.3 環境変数との優先順位

OTel の標準の環境変数も効く。優先の順は次のとおり(上が強い)。

1. コマンドの引数(§4.2)
2. conf の `option.telemetry`
3. OTel の標準の環境変数
4. この仕様の既定値

| conf のキー | 対応する環境変数 |
| --- | --- |
| `endpoint` | `OTEL_EXPORTER_OTLP_ENDPOINT`(信号ごとの `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` などがあればそちらが先) |
| `protocol` | `OTEL_EXPORTER_OTLP_PROTOCOL` |
| `service_name` | `OTEL_SERVICE_NAME` |
| `sample_ratio` | `OTEL_TRACES_SAMPLER` が `parentbased_traceidratio` のときの `OTEL_TRACES_SAMPLER_ARG` |
| `traces` / `metrics` / `logs` | `OTEL_TRACES_EXPORTER` / `OTEL_METRICS_EXPORTER` / `OTEL_LOGS_EXPORTER` が `none` なら無効 |

- `endpoint` がどこにも無ければ、gRPC は `http://localhost:4317`、HTTP は `http://localhost:4318`。
- `enable` に対応する環境変数は作らない(OTel に標準が無い。`OTEL_SDK_DISABLED=true` は `enable: true` を打ち消す、の向きだけ効く)。
- 送るときのヘッダ(認証)・タイムアウト・圧縮・TLS は conf のキーにしない。`OTEL_EXPORTER_OTLP_HEADERS`・`OTEL_EXPORTER_OTLP_TIMEOUT`・`OTEL_EXPORTER_OTLP_COMPRESSION`・`OTEL_EXPORTER_OTLP_CERTIFICATE` など、opentelemetry-otlp が読む環境変数に任せる。
- `OTEL_RESOURCE_ATTRIBUTES` は Resource に足す(§5)。juiz が決める属性と重なれば juiz の値が勝つ。
- メトリクスを送る間隔は `OTEL_METRIC_EXPORT_INTERVAL`(既定 60000 ms、OTel の既定)。conf のキーにはしない。

### 4.4 feature が足りないとき

| 書いたこと | feature | 振る舞い |
| --- | --- | --- |
| `enable: true`(または `--otel`) | `otel` 無し | 起動時に警告を 1 回出して無視する(`option.telemetry.enable is set but this juiz was built without the feature otel`)。起動は止めない |
| `protocol: http/protobuf` | `otel` だけ(`otel-http` 無し) | 警告を 1 回出し、gRPC で送る。`endpoint` を書いていなければ gRPC の既定(4317)を使う |
| `enable: false` | どれでも | 何もしない。他のキーの値の検査(§4.5)だけはする |

起動を止めないのは、同じ conf を feature の違うバイナリで使い回せるようにするため。

### 4.5 値の誤り

- `protocol` が `grpc`・`http/protobuf` 以外、`sample_ratio` が 0.0〜1.0 の外か数でない、`ec_spans` が `off`・`overrun`・`all` 以外、bool のキーが bool でないときは、起動をエラーで止める(conf の書き間違いは早く知らせる)。
- `endpoint` が URL として読めないときもエラーにする。つながるかどうかは起動時に確かめない(collector が後から立ち上がってもよい)。

### 4.6 初期化と終了

- System の起動の初め(ブローカーを立てる前)に provider を作り、OTel の大域の provider に置く。ログの橋(§9)も同じときに付ける。
- span・ログは BatchSpanProcessor・BatchLogProcessor、メトリクスは PeriodicReader で、別のスレッドからまとめて送る。呼び出しの道筋で送らない。
  - `traces: false` ならトレースの provider を、`metrics: false` ならメトリクスの provider を、`logs: false` ならログの provider を作らない。3 つとも false なら何も作らない(Step 5・6 で決めた)。
  - メトリクスの exporter も span と同じく、exporter 用の tokio の runtime の上で送る。送れなかったときの警告も §10.3 のとおり 1 分に 1 回まで。temporality は opentelemetry-otlp の既定(cumulative)。
- System を止めるとき(Ctrl-C など)は、ブローカーを止めた後に provider を flush して閉じる。flush は合わせて 5 秒で打ち切る。打ち切ったら警告を 1 回出して終わる。
- 1 つのプロセスに System は 1 つ。同じプロセスで provider を 2 度作らない(テストでは in-memory の provider を直接渡す口を薄い口に用意する)。

## 5. Resource の属性

| 属性 | 値 |
| --- | --- |
| `service.name` | §4.1 の `service_name`。既定は System の名前(ネームスペース付きの登録名、naming.md §4)。名前が無ければ `juiz` |
| `service.namespace` | System の既定ネームスペース。ルートなら付けない |
| `service.instance.id` | System の UUID(`system/profile` の `system_store.uuid`) |
| `service.version` | juiz の版(`CARGO_PKG_VERSION`、例 `0.7.0`) |
| `juiz.system.name` | System の名前(`service_name` を書き換えても元の名前が残るように) |
| `juiz.package.name` / `juiz.package.version` | `juiz run` で .juizapp から起動したときのパッケージの名前と版。無ければ付けない |
| `host.name` | 機械のホスト名 |
| `process.pid` | プロセス ID |

`OTEL_RESOURCE_ATTRIBUTES` の値は足すが、表の属性と重なれば表の値が勝つ(§4.3)。

## 6. トレース

### 6.1 共通の決まり

- 属性の名前は、OTel の semantic conventions にあるものはそれを使い、juiz に固有のものは `juiz.` で始める。semantic conventions の RPC・messaging はまだ安定版でないので、Step 1 で使う版(`opentelemetry-semantic-conventions` の版)を決め、この節に書き足す。
  - 決めた版(Step 1、#711): semantic conventions **1.42.0**(`opentelemetry-semantic-conventions` 0.33.1 の `SCHEMA_URL`)。juiz の tracer の InstrumentationScope(名前 `juiz`、版は juiz の版)の schema_url に `https://opentelemetry.io/schemas/1.42.0` を付ける。`opentelemetry-semantic-conventions` のクレートは依存に入れず、名前は文字列で書く。
  - 1.42.0 では §6.6 の `rpc.system` が `rpc.system.name` に改められ、`rpc.service` は廃止されて `rpc.method` に `<サービス>/<メソッド>` の形で入れることになった。§6.6 は Step 3(#713)で 1.42.0 の名前に合わせて直した(`rpc.system.name`、`rpc.method` = `<class_name>/<function_name>`、`rpc.service` は付けない)。
- span の名前は数が限られるもの(種類と名前)にし、引数の値・時刻・連番を入れない。Process・Topic・EC の名前は System の中で数が限られるので入れてよい。
- 引数・戻り値の中身は span にも属性にも入れない(大きさと秘密のため)。
- 失敗したら span の status を Error にし、文にエラーの表示(`JuizError` の Display)を入れ、`error.type` に `JuizError` の変種の名前(例 `ProcessNotFoundError`)を入れる。他の種類のエラーは `anyhow` の型名の代わりに `_OTHER`。
- 時間は OTel の SDK が付ける。juiz が自分で時刻を属性に入れない。

### 6.2 Process

`juiz_core/src/processes/implementations/process_impl.rs` の `ProcessImpl` で span を作る。Rust・Python・C++・Haskell・Zig のどの言語の Process も、コンテナの Process も Composite も `ProcessImpl` を通るので、言語の SDK は触らない。

| 入口 | span の名前 | 種類 |
| --- | --- | --- |
| `call` | `process.call <名前>` | INTERNAL |
| `call_partial` | `process.call_partial <名前>` | INTERNAL |
| `invoke` | `process.invoke <名前>` | INTERNAL |
| `execute` | `process.execute <名前>` | INTERNAL |
| `push_by` | `process.push_by <名前>` | INTERNAL |

- `<名前>` は Process の名前(ID の `::` の前の最後の要素、例 `capture0`)。コンテナの Process は `process.call <コンテナの名前>.<名前>`。
- 同じ Process の入口が、その Process の別の入口の中から呼ばれたとき(`call_partial` → `call`、`execute` → `invoke` → `call`)は、内側の span を作らない。外側の span に属性を足す。1 回の `execute` は span 1 つ。
- `invoke` がメモを使って本体を呼ばなかったときも span は作り、`juiz.process.memo_hit = true` を付ける。`run_on: updated` で何もしなかった `execute` は `juiz.process.skipped = true` を付ける(conditional-dataflow.md §5.3)。
- 値なし(none_marked)を返したら `juiz.process.output_none = true`。

| 属性 | 値 |
| --- | --- |
| `juiz.process.id` | Process の ID(例 `core://core/process/capture0::capture`) |
| `juiz.process.type_name` | 型の名前 |
| `juiz.process.class` | `process` / `container_process`(profile の `class_name`) |
| `juiz.process.composite` | Composite のとき `true` |
| `juiz.process.language` | manifest の `language`(#550) |
| `juiz.container.id` | コンテナの Process のとき、コンテナの ID |
| `juiz.process.operation` | `call` / `call_partial` / `invoke` / `execute` / `push_by` |
| `juiz.process.memo_hit` / `skipped` / `output_none` | 上のとおり。当てはまるときだけ付ける |
| `juiz.composite.case` | Composite の match で選んだ枝(composition.md §3.5、§5.4 の trace と同じ表し方)。match の評価(条件付きデータフロー Step 6.1、#720)が入った後に付ける。Step 1 では付けない |

Composite の中の子の Process は、それぞれ子の span になる(Composite の span の下に並ぶ)。

### 6.3 Connection

| 操作 | span の名前 | 種類 | 親 |
| --- | --- | --- | --- |
| push(上流の結果を下流へ送る) | `connection.push <接続の名前>` | INTERNAL | 上流の Process の span |
| pull(下流が上流の値を取りに行く) | `connection.pull <接続の名前>` | INTERNAL | 下流の Process の span |

- push の下流の `push_by`・pull の上流の `invoke` は、この span の子になる。データフローの 1 回の流れが 1 本のトレースになる。
- 属性: `juiz.connection.id`、`juiz.connection.type`(`push` / `pull`)、`juiz.connection.source.id`・`juiz.connection.destination.id`(Process の ID)、`juiz.connection.arg_name`、接続の `case` で流さなかったとき `juiz.connection.case_matched = false`(conditional-dataflow.md)。
- 下流が別の System にあるときは、この span の子にブローカーの CLIENT span(§6.6)ができる。
- `<接続の名前>` は `<上流の名前>-><下流の名前>.<引数の名前>`(例 `connection.push capture0->filter0.image`)。Process の名前は §6.2 と同じ(コンテナの Process は `<コンテナの名前>.<名前>`)。System の中で数が限られるので span の名前に入れる(§6.1)。
- Apply の接続(conditional-dataflow.md §3)は push と同じく `connection.push` で、`juiz.connection.type = "apply"`。下流の `apply_by` は span を作らないので、この span の下には何もない。
- Pull の接続は、上流の execute の後の送り出しでは span を作らない(何も送らないため)。
- `juiz.connection.case_matched = false` は、上流の結果が値なしでなく、`case` に合わなかったときだけ付ける。上流がもともと値なしなら付けない。
- Topic へ送る接続・Topic から受け手へ送る接続は、Connection の span を作らない(§6.4)。Topic の Process は型の名前が `topic` であることで見分ける(core_worker の `connection_profile` と同じ)。

### 6.4 Topic

Topic の publish と受け手の処理は、親子でなく span link でつなぐ(OTel の messaging の考え方)。受け手は複数あり、別のスレッドで動き、受け手の処理は受け手の System の側のトレースに入れたいため。

| 操作 | span の名前 | 種類 |
| --- | --- | --- |
| publish(`push`) | `topic.publish <Topic の名前>` | PRODUCER |
| 外から届いた値を配る(`push_from_external`) | `topic.receive <Topic の名前>` | CONSUMER |
| 受け手の Process の実行 | `process.push_by <名前>`(§6.2) | INTERNAL |

- publish の span は、publish した Process の span の子。
- 受け手の Process の span は新しいトレースの根にし、publish の span(外から届いたときは `topic.receive` の span)への link を 1 つ持つ。
- `topic.receive` の span の親は、ブローカーで運ばれてきた文脈(§7)。送り手の System の publish から、受け手の System の `topic.receive` までが 1 本のトレースになり、そこから受け手の Process へは link でたどる。
- 属性: `messaging.system = "juiz"`、`messaging.destination.name = <Topic の名前>`、`messaging.operation.type`(`send` / `receive` / `process`)、`messaging.destination.subscription.count`(publish のときの受け手の数)。
- push の失敗(#301)は、publish の span に event `juiz.topic.push_failed` として付ける(属性 `juiz.topic.subscriber.id`)。受け手を外したときは event `juiz.topic.subscriber_dropped`。

Step 2(#712)で決めた細かいところ:

- Topic の span は、Topic の Process(`TopicPtr` の中の `ProcessImpl`)の `push_by` で作る。publish した Process の span → `topic.publish` の間に Connection の span は挟まない(§6.3)。Topic の Process の `process.*` の span は作らない。
- どちらの span になるか:

  | 値の来かた | span |
  | --- | --- |
  | この System の Process が publish した(Topic への接続) | `topic.publish` |
  | System の外の口から `topic/push` された(`TopicPtr::push` の送り手の UUID が無い) | `topic.publish` |
  | ほかの System から転送されてきた(`TopicPtr::push` の送り手の UUID がある) | `topic.receive` |
  | juiz の外(C ABI ブローカーの Topic の口、ROS 2 など)から取り込んだ(`push_from_external`) | `topic.receive` |

- 受け手の Process の span(新しいトレースの根)には、link のほかに属性 `messaging.system`・`messaging.destination.name`・`messaging.operation.type = "process"` を付ける。
- `messaging.destination.subscription.count` は、その publish で値を渡そうとした先の数: この System の受け手の Process(Topic から出る接続)+ 転送先の System + juiz の外へ書く口。失敗した転送先も数える。`topic.receive` には付けない。
- `messaging.destination.name` はネームスペースを含む Topic の名前(例 `robot0/image`)。
- `topic.publish` / `topic.receive` には `juiz.process.*` の属性を付けない。

### 6.5 EC

`juiz_core/src/ecs/` の EC(timer_ec・main_loop_ec・one_shot_ec)の 1 周期を span にするかどうかは `ec_spans`(§4.1)で決める。周期の数字は、`ec_spans` によらず必ずメトリクス(§8.2)で取る。

| `ec_spans` | 振る舞い |
| --- | --- |
| `off` | 周期の span を作らない。EC から動く Process の span も作らない(EC の下はメトリクスだけ) |
| `overrun`(既定) | 周期ごとに span を作るが、送るのは処理が周期を超えた回だけ。超えなかった回の span は、その下の Process・Connection の span ごと捨てる |
| `all` | 周期ごとに span を作り、`sample_ratio` に従って送る |

- span の名前は `ec.cycle <EC の名前>`、種類は INTERNAL、トレースの根。EC が動かす Process の span はその子。
- 属性: `juiz.ec.id`、`juiz.ec.type_name`(`TimerEC` など)、`juiz.ec.rate.target`(Hz、timer_ec のとき)、`juiz.ec.lateness`(秒、予定の開始時刻からの遅れ)、`juiz.ec.overrun`(bool)。
- `overrun` の作り方: juiz が自分の SpanProcessor を Batch の手前に挟み、根が `ec.cycle` のトレースの span を、根が閉じるまで EC ごとの箱に溜める。根が `juiz.ec.overrun = true` で閉じたら箱の span を後ろへ流し、そうでなければ捨てる。
  - 箱は EC ごとに 1 つで、使い回す(周期ごとに割り当てない)。1 周期に溜める span は 1024 個まで。超えた分は捨て、根に `juiz.ec.dropped_spans` を付ける。
  - `overrun` の周期は `sample_ratio` を見ない(送るかどうかは超えたかどうかで決まる)。
  - 周期の中でブローカー越しに呼んだ先へは、`traceparent` のサンプルの印を 0 にして送る(§7)。超えたかどうかは呼んだ先ではわからないため、`overrun` のトレースはその System の中だけになる。
- 1 周期の中で、周期の時間を超えた(次の予定の開始を過ぎた)ことを「超過」と呼ぶ。main_loop_ec・one_shot_ec には周期が無いので、`overrun` では超過にならず、送らない(`all` なら送る)。

Step 5(#715)で決めた細かいところ:

- 周期は `ExecutionContextCore::svc` で囲む(§3.2 の `EcCycleObserver`)。EC のプラグイン(timer_ec など)は自分の juiz_core を持つが、口は trait object なので、プラグインから `svc` を呼んでもホストの provider で測る。timer_ec(組み込み・プラグインとも)は予定の開始時刻と周期を `svc_scheduled` で渡す。
- 周期の span の中では、EC のスレッドの印(`ec_scope`、Step 1)があっても Process・Connection・ブローカーの span を作る。`off` のときは、印の無いスレッドから `svc` を呼んでも、周期の中では作らない。
- `juiz.ec.rate.target` は周期の予定を持つときだけ、`juiz.ec.lateness` も同じ。`juiz.ec.overrun` は周期の span に必ず付ける(予定が無ければ false)。
- `overrun` の箱は EC のスレッドごとのスレッドローカルに持つ(EC ごとに周期のスレッドが 1 つなので、EC ごとの箱と同じ)。周期の中でそのスレッドで閉じた span はすべて箱に入る。Topic の受け手の span(§6.4 で新しい根になる)も入り、周期といっしょに流すか捨てるかが決まる。
- 根を必ずサンプルするのは juiz の sampler(`JuizSampler`、ParentBased + TraceIdRatioBased を包む)。周期の根を作る間だけ印を立てる。
- 呼んだ先へサンプルしない印で送るのは `BrokerSpan::inject`(§7.3 の `trace`・HTTP のヘッダとも)。`all` のときはそのまま送る。

### 6.6 ブローカー

ブローカー越しの呼び出しは、呼ぶ側(BrokerProxy)に CLIENT span、受ける側(CRUDBroker の振り分けの入口)に SERVER span を作る。同じプロセスの中のブローカー(core・local)では作らない。

| 側 | span の名前 | 種類 |
| --- | --- | --- |
| BrokerProxy の要求 | `<class_name>/<function_name>`(例 `process/call`) | CLIENT |
| ブローカーが要求を受けたとき | `<class_name>/<function_name>`。振り分けの表に無い名前なら `juiz` | SERVER |

| 属性 | 値 |
| --- | --- |
| `rpc.system.name` | `juiz` |
| `rpc.method` | `<class_name>/<function_name>`(`process/call`・`container_process/execute`・`topic/push`・`system/profile` など)。受ける側で振り分けの表に無い名前なら `_OTHER` |
| `rpc.method_original` | 受ける側で `rpc.method` を `_OTHER` にしたとき、届いた `<class_name>/<function_name>` |
| `juiz.broker.type` | `http` / `ipc` / `qmp` / `zenoh` / `ros2` / その他のブローカーの `type_name` |
| `juiz.broker.method` | `create` / `read` / `update` / `delete`(`param` の `method_name`) |
| `juiz.target.id` | 呼んだ先の ID(`param` の `identifier`)。無ければ付けない |
| `server.address` / `server.port` | CLIENT のとき、つなぎ先(わかるとき) |
| `juiz.frame.request.bytes` / `juiz.frame.response.bytes` | JZF1 フレームを使う通り道のとき、フレームの大きさ(共有メモリの本体は含めない) |

- 受ける側の SERVER span の下に、そこから呼んだ Process の span(§6.2)が子として並ぶ。
- 受ける側の span の名前と `rpc.method` に届いた名前をそのまま使わないのは、URL の道から来るので数が限られないため(semantic conventions 1.42.0 の `_OTHER` の決まり。Step 3 で決めた)。呼ぶ側は juiz が決めた名前しか送らないので、そのまま使う。
- HTTP の属性(`http.request.method`・`url.path` など)は付けない。ブローカーの種類によらず同じ属性にするため。
- HTTP のブローカーでは、`container/model`(生のバイト列で返す道、container-model.md §6.2)も SERVER span にする。管理画面の配信(`/ui`)・OpenAPI の定義(`/api-docs/openapi.json`・`system/openapi.json`)・Swagger UI は span にしない。
- `system/walk`・`profile` のような管理の要求も span になる。量が多い管理画面の定期の読み出しは、`sample_ratio` で減らす。
- HTTP では、tower-http の `trace` の span は OTel に出さない(`log` の span と OTel の span を 2 つ作らない)。
- `server.address`・`server.port` は HTTP のときだけ付ける。IPC は住所とポートを持たず(名前だけ)、C ABI のブローカー(qmp・zenoh・ros2 など)は名前の形をプラグインが決める(ros2 は `<instance>:<domain_id>`)ので、ホストは付けない(Step 4 で決めた)。
- IPC の `create` / `shm` / `attach`(共有メモリの領域を渡す要求、large-data.md §6.6)は振り分けに回さないので、SERVER span を作らない。

### 6.7 言語の SDK の中の span(Python)

Python の Process の中で opentelemetry-python の API で作った span を、juiz の Process の span(§6.2)の子にする(Step 8、#718)。

```text
process.call detect0      (juiz が作る。juiz の exporter で送る)
  └ yolo.infer            (Python の中で opentelemetry-python が作る。Python の SDK の exporter で送る)
```

- juiz は Python の関数(Process・ContainerProcess の本体)を呼ぶ間だけ、今の文脈(§7.6 の `Context::current()`、ふつうは §6.2 の Process の span)を `traceparent`・`tracestate`(§7.1)にして、opentelemetry-python の文脈(`opentelemetry.context`、contextvars)に attach する。関数から戻ったら detach する。読むのは W3C Trace Context の propagator(`TraceContextTextMapPropagator`)で、利用者が大域の propagator を変えていても使わない。
- 中で作った span は remote の親を持つ子になり、同じ trace_id になる。サンプルするかは、Python の SDK が ParentBased(既定)なら juiz の印に従う。`ec_spans: overrun` の周期の中では、ほかの System へ運ぶとき(§6.5)と同じく、サンプルしない印で渡す。
- Python の中の span を送るのは Python の SDK。juiz は Python の TracerProvider・exporter を作らない。利用者が Process のファイル(読み込まれるときに 1 度動く)などで opentelemetry-sdk の TracerProvider を作り、送り先と `service.name` を決める。juiz と同じ collector に送れば、Jaeger などで 1 本のトレースに見える。
- 渡すのは、OTel を有効にしていて(§4)今の文脈に span があるときだけ。feature `otel` が無い・有効にしていない・EC の下で span を作らない(§6.5 `off`)ときは、Python のモジュールを探しにも行かない。
- Python に opentelemetry-api が入っていなければ、最初の 1 回に info のログを出して、あとは何もしない(結果を覚える。途中で入れたら juiz を起動し直す)。attach に失敗したら debug のログを出して、文脈を渡さずに呼ぶ。どちらも Process の呼び出しは失敗にしない。
- juiz_app(Python を埋め込む、feature `embed-python`)は、終わるときに Python の atexit が動かないので、System を止めるとき(§4.6 の flush の前)に、opentelemetry-python の大域の TracerProvider の `force_flush(timeout_millis=5000)` を呼ぶ。Python に文脈を渡したことが無ければ呼ばない。pip の juiz(extension-module)は Python が終わるときに opentelemetry-python が自分で flush するので呼ばない。大域の provider を使わず自分で作った provider は、利用者が flush する。
- 範囲外: Python の Container の作成(factory)の中の span、Python の Process の中から juiz の別の Process を呼ぶとき(プロキシ・ブローカー越し)に Python の span を親にすること(juiz の側は呼んだ Process の span の文脈のまま続く)、Python 以外の言語の SDK(§14)。

## 7. 文脈の運び方

### 7.1 形式

W3C Trace Context(`traceparent`・`tracestate`)を使う。OTel の `TraceContextPropagator` で読み書きする。baggage は運ばない(§14)。

- 送る側は、そのときの文脈(CLIENT span)を `traceparent` に書く。サンプルしない文脈でも書く(受け手が親に従うため)。
- 受ける側は、読めた文脈を SERVER span の親にする。無い・壊れているときは、文脈なし(新しい根)として扱い、エラーにしない。壊れていたときは debug のログを出す。
- 有効にしていない juiz は、書かず、読んでも使わない。

### 7.2 HTTP

- reqwest の BrokerProxy(`http_broker_proxy.rs`)は、要求のヘッダに `traceparent`(と `tracestate`)を書く。`container/model` のように 1 回の要求で HTTP を 2 回送るときは、どちらにも同じ CLIENT span の文脈を書く。
- axum のブローカー(`http_router/any.rs`・`container.rs` の handler)は、ヘッダから読む。読むのは async の handler の中で、SERVER span は Process を動かす `spawn_blocking` の中で作る(§7.6)。
- 管理画面(webui)のブラウザ側で付けることは、この仕様では決めない(後回し)。付いて来れば読む。

### 7.3 JZF1 フレームの `trace` キー

IPC・qmp・zenoh・ros2 の juiz 同士の通り道・Rust プラグインの C ABI は、どれも JZF1 フレーム(large-data.md §3)を使う。そのヘッダに省略できるキー `trace` を足す。

```json
{
  "id": 17,
  "kind": "request",
  "param": {"method_name": "update", "class_name": "process", "function_name": "call",
            "identifier": "ipc://cam0/process/capture0::capture"},
  "map": {"gain": {"value": 1.5}},
  "trace": {"traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "tracestate": "vendor=abc"}
}
```

| キー | 必須 | 中身 |
| --- | --- | --- |
| `trace.traceparent` | ○ | W3C の `traceparent` の文字列 |
| `trace.tracestate` | | W3C の `tracestate` の文字列。空なら省く |

- `trace` は `kind: request` のときだけ付ける。応答・エラー応答には付けない。受け手は応答に付いていても無視する。
- `trace` を `param` に入れない。`param` は CRUDBroker の振り分けの入力で、値をすべて文字列で持ち、Process の引数の扱いとぶつかるおそれがあるため。
- `trace` の値はオブジェクト。後で他の伝播のキー(baggage など)を足せるようにするため。知らない中のキーは無視する。
- `tracestate` は W3C の上限(512 文字)を超えたら送る側で落とす。
- ホストの `juiz_sdk::frame::FrameHeader` に `trace: Option<FrameTrace>` を足す。`skip_serializing_if = "Option::is_none"` で、無ければ出さない。
- 書くのは BrokerProxy(IPC・C ABI)の CLIENT span を始めた後で、その span の文脈を書く。読むのは受け口(IPC の接続のスレッド、C ABI の `host->handle`)で、SERVER span の親にする(§6.6)。
- 共有メモリの本体を持つ Topic の push(large-data.md §6.4)は、`topic/push` の要求のフレームに `trace` を書く。受け手はすぐ応答し、本体を配る `ipc-shm-*` のスレッドで、届いた文脈を親にして SERVER span を作る(応答の後なので、呼ぶ側の CLIENT span が閉じた後に始まることがある)。受け箱で捨てた通知の文脈は捨てる。`shm` / `attach` の要求には書かない。

### 7.4 古い juiz・プラグインとの混在

- `FrameHeader` は `deny_unknown_fields` を付けていないので、古い juiz は `trace` を無視する。新旧の juiz を混ぜて動かせ、古い側でトレースが切れるだけ。
- C ABI のブローカー(broker-plugin-abi.md)はフレームの中を見ずに運ぶので、qmp・zenoh・ros2 のプラグインは変えなくてよい。ABI の版は上げない。
- Rust プラグインの C ABI(rust-plugin-abi.md §5)でホストがプラグインの Process を呼ぶときも、ホストは `trace` を付けてよい。今のグルーは読まず(`pose_port` と同じく知らないキーとして無視、rust-plugin-abi.md §8.4)、ABI の版も変えない。プラグインの中の span をつなぐのは対象外(§14)。Step 4 では付けていない(読む側が無く、ホストの Process の span がすでに呼び出しを囲むため)。

### 7.5 ROS 2

- ros2 ブローカーの juiz 同士の通り道(ros2-broker.md §4、DDS-RPC で JZF1 フレームを運ぶ)は、§7.3 のまま `trace` が届く。
- ROS 2 の topic・service への橋(ros2-broker.md §5 以降)では、文脈を運ばない(Q4)。ROS 2 のメッセージに入れ物が無いため。juiz → ROS は publish の span(§6.4)で終わり、ROS → juiz は `topic.receive` の span が新しい根になる。ROS 2 の側で OTel を使っていても、juiz のトレースとはつながらない。

### 7.6 System の中

- 同じスレッドで進む呼び出しは、OTel の `Context::current()`(スレッドローカル)で親子がつながる。
- スレッドをまたぐところ(tokio の `spawn_blocking`、EC のスレッド、Topic の受け手へ配るスレッド、C ABI ブローカーの `host->handle` を呼ぶスレッド)では、渡す側で `Context` を取り、受ける側で `attach` しなければならない。口は `telemetry::TraceContext`(渡す側で `TraceContext::current()`、受ける側で `attach()`。戻り値を持っている間だけ効く)。
- `Context` を運ぶのは文脈だけ。span の終わりは作ったスレッドで閉じる。

洗い出した結果(Step 2、#712、2026-12-01 の main):

| 場所 | 今の作り | 扱い |
| --- | --- | --- |
| Process の呼び出し、Composite の子、Connection の push・pull | 同じスレッドで進む | `Context::current()` のまま親子がつながる。運ぶものは無い(Step 2) |
| Topic の受け手への配り(`Outlet::push` → 受け手の `push_by`) | 同じスレッドで進む | 受け手を根にするため、配る間だけ空の `Context` を置き、link を付ける(§6.4、Step 2) |
| Topic の転送(`topic_push`・共有メモリの通知) | 送る側はブローカーのプロキシを同じスレッドで呼ぶ。受ける側は IPC のスレッド・`ipc-shm-*` の配達のスレッドで `topic/push` を受ける | System の外へ出るので、文脈はフレーム・ヘッダで運ぶ(§7.2・§7.3、Step 3・4)。受ける側は届いた文脈を親にして `topic.receive` を作る |
| HTTP ブローカーの `spawn_blocking`(`http_router/any.rs`・`container.rs`) | axum の handler(async)から、ブロッキングのスレッドで Process を動かす | handler で `traceparent` から作った文脈を `TraceContext::extract` で `TraceContext` にして `spawn_blocking` に渡し、中で SERVER span の親にする(Step 3 で入れた)。async の handler では `Context::current()` に頼らない(タスクがワーカーのスレッドを移るため) |
| IPC ブローカーの受け手(`ipc-*` のスレッド)、C ABI ブローカーの `host->handle` | プラグイン・接続ごとのスレッドでフレームを受けて CRUD に回す | フレームの `trace` を読んで、そのスレッドで SERVER span の親にする(§7.3、Step 4 で入れた)。スレッドをまたいで `Context` を運ぶ必要は無い |
| IPC の共有メモリの配達(`ipc-shm-*` のスレッド) | 接続のスレッドが通知を受け箱に入れ、配達のスレッドが Topic に push する | 通知に、フレームの `trace` から読んだ文脈を入れて運び、配達のスレッドで SERVER span の親にする(§7.3、Step 4 で入れた) |
| local ブローカー(同じプロセスの中のブローカー。#748 までは messenger 系) | 呼ぶ側のスレッドから、チャンネルで `local_broker` のスレッドへ要求を渡す | チャンネルで要求(CapsuleMap)と一緒に `TraceContext::current()` を渡し、ブローカーのスレッドで `attach` してから振り分ける(Step 4 で決めた)。CapsuleMap の `param` には入れない(§7.3 と同じ理由)。同じプロセスの中なので CLIENT・SERVER の span は作らず(§6.6)、呼んだ先の Process の span が呼ぶ側の span の子になる |
| EC のスレッド(holder の周期スレッド・`spawn_blocking`、`System::spin`) | EC ごとのスレッドで Process を動かす | `ec.cycle` の span がトレースの根(§6.5)なので、外から運ぶ文脈は無い。周期の span の中だけ、EC の下でも span を作る(Step 5 で入れた) |
| transformations・naming の裏のスレッド | 定期の同期・問い合わせ | Process の呼び出しのトレースに含めない。運ばない |

## 8. メトリクス

### 8.1 共通の決まり

- 時間は秒(`s`)の histogram、大きさはバイト(`By`)の histogram、回数は counter(単位 `{call}` などの注記)。OTel の単位の書き方に従う。
- histogram の境界は OTel の SDK の既定を使わず、ロボットの周期に合わせた境界を決める(秒で 0.0001・0.0005・0.001・0.002・0.005・0.01・0.02・0.05・0.1・0.2・0.5・1・2・5・10)。大きさは 1 KiB から 4 倍ずつ 1 GiB まで。計器を作るときの助言(`with_boundaries`)で付ける(Step 5 で決めた。View は opentelemetry_sdk 0.33 では unstable の feature が要るため使わない)。collector の側の View で変えてもよい。
- 計器の InstrumentationScope は tracer と同じ(名前 `juiz`、版は juiz の版、schema_url は §6.1 の 1.42.0)。
- 属性の数は限る。Process・EC・Topic の ID は System の中で数が限られるので付けてよい。引数の値・接続先のポート番号以外の動く値は付けない。
- 足し込みは呼び出しの道筋で行うが、固定のバケツへの加算だけにし、割り当てをしない。送るのは PeriodicReader(§4.6)。

### 8.2 名前の一覧

| 名前 | 種類 | 単位 | 属性 | 中身 | Step |
| --- | --- | --- | --- | --- | --- |
| `juiz.process.duration` | histogram | s | `juiz.process.id`・`juiz.process.operation`・`error.type`(失敗のとき) | Process の 1 回の処理の時間。回数はこの histogram の count で見る | 5 |
| `juiz.ec.period` | histogram | s | `juiz.ec.id` | 実際の周期(前の回の開始からこの回の開始まで)。平均・ばらつき・p99・最大が見える | 5 |
| `juiz.ec.execution.duration` | histogram | s | `juiz.ec.id` | 1 回の処理にかかった時間 | 5 |
| `juiz.ec.lateness` | histogram | s | `juiz.ec.id` | 予定の開始時刻からの遅れ | 5 |
| `juiz.ec.overrun` | counter | `{cycle}` | `juiz.ec.id` | 処理が周期を超えた回数 | 5 |
| `juiz.ec.rate.target` | gauge | Hz | `juiz.ec.id` | 設定した周期(比べる基準)。timer_ec のとき | 5 |
| `juiz.broker.request.duration` | histogram | s | `rpc.method`・`juiz.broker.type`・`juiz.broker.side`(`client` / `server`)・`error.type` | ブローカー越しの要求の時間 | 5 |
| `juiz.broker.frame.size` | histogram | By | `juiz.broker.type`・`juiz.broker.side`・`juiz.frame.kind`(`request` / `response`) | JZF1 フレームの大きさ(共有メモリの本体は含めない) | 5 |
| `juiz.broker.shm.bytes` | counter | By | `juiz.broker.type` | 共有メモリで渡した本体のバイト数(large-data.md §6) | 5 |
| `juiz.topic.publish` | counter | `{message}` | `messaging.destination.name` | publish した回数 | 5 |
| `juiz.topic.push.failures` | counter | `{failure}` | `messaging.destination.name`・`juiz.topic.subscriber.id` | 受け手への push の失敗(#301 の数え上げ) | 5 |
| `juiz.topic.subscriber.dropped` | counter | `{subscriber}` | `messaging.destination.name` | 失敗が続いて外した受け手の数(#301) | 5 |

- EC の数字は周期ごとに送らない。プロセスの中で足し込み、exporter が間隔(§4.3)ごとにまとめて送る。1 kHz の EC でも送る量は変わらない。

Step 5(#715)で決めた細かいところ:

- `juiz.process.duration` は §6.2 と同じく、同じ Process の入口の入れ子(execute → invoke → call)は外側の 1 回だけ数える。Topic の Process は数えない(`juiz.topic.publish` で数える)。EC の下(`ec_spans: off` を含む)でも、トレースを有効にしていなくても取る。
- `juiz.ec.period`・`juiz.ec.execution.duration` はどの EC でも取る(main_loop_ec の周期も見える)。`juiz.ec.lateness`・`juiz.ec.overrun`・`juiz.ec.rate.target` は周期の予定を持つ EC(timer_ec)だけ。`juiz.ec.id` は EC の ID(`core://core/ExecutionContext/<名前>::<型>`)。
- `juiz.broker.request.duration` の `rpc.method` は span と同じ(受ける側で振り分けの表に無い名前は `_OTHER`)。`juiz.target.id` は付けない(数が限られないため)。HTTP も数える。同じプロセスの中のブローカー(core・local)は数えない(§6.6 と同じ)。
- `juiz.broker.frame.size` は IPC と C ABI のブローカー(qmp・zenoh・ros2 など)の、ホストが読み書きするフレーム 1 つごと。エラー応答は `response` に数える。読めなかったフレームは数えない。HTTP は JZF1 を使わないので数えない。
- `juiz.broker.shm.bytes` は送る側(IPC の BrokerProxy が共有メモリの通知を送ったとき)で数える。受ける側では数えない(1 回を 2 度数えないため)。
- `juiz.topic.publish` は publish(この System の Process・System の外の口から push された値)だけを数える。ほかの System・juiz の外から届いた値(§6.4 の `topic.receive`)は数えない。
- `juiz.topic.push.failures` の `juiz.topic.subscriber.id` は転送先の System の UUID。
- `metrics: true` でも `traces: false` は許す(逆も)。EC の数字はトレースの有無と関係なく取る。

## 9. ログ

- `log` のログを、今の env_logger(標準エラー)に加えて OTel のログにも流す(`opentelemetry-appender-log`)。env_logger の出力は変えない。
- OTel に流すログの段階は、`log` の最大の段階(`RUST_LOG`)と同じ。別の段階は決めない。
- 流すときの `Context::current()` に span があれば、そのログに trace_id・span_id を付ける。
- `logs: true` のときだけ流す。`logs: false`(既定)なら橋を付けない。
- juiz_app の `try_init`(`juiz_app/src/lib.rs`)の前後で env_logger と橋を 1 つのロガーにまとめる。`log` は大域のロガーが 1 つなので、両方へ配るロガーを juiz が持つ。
- OTel の SDK そのものが出すログ(exporter の失敗など)を OTel のログに流してはならない(送れないときに回り続けるため)。

Step 6(#716)で決めた細かいところ:

- 大域のロガーは juiz_core の `telemetry::JuizLogger`(§3.2)。env_logger の `Logger` を中に持ち、env_logger の段階(`RUST_LOG`)を通ったログだけを、env_logger に書いた後で OTel の橋にも渡す。橋は `option.telemetry.logs: true` で初期化(§4.6)したときに付け、終了で外す。橋が無いときは atomic な bool 1 つを見て戻る。
- ロガーは起動の初め(conf を読む前)に置くが、OTel に流すのは橋を付けた後(System の起動の初め)からのログだけ。その前のログは env_logger にだけ出る。
- trace_id・span_id は OTel の SDK が流すときの `Context::current()` から付ける。Process・Connection・Topic・ブローカーの span は持っている間そのスレッドの文脈になる(§6・§7.6)ので、その中のログに付く。サンプルしなかった span の中のログにも付く(flags は `sampled` でない)。span の外のログには付けない。
- 流さないもの: target が `opentelemetry`・`juiz_core::telemetry`・`tonic`・`h2`・`hyper`・`tower`・`reqwest` で始まるログ(OTel の SDK・exporter・その下の通信と、juiz の telemetry の警告。exporter の送れなかった警告もここ)、exporter の runtime のスレッド(`juiz_otel`)のログ、橋に渡している最中に出たログ。
- 送り方は span と同じ: BatchLogProcessor(間隔・上限は `OTEL_BLRP_*`)、exporter の tokio の runtime の上で送り、送れなかった警告は 1 分に 1 回まで(§10.3)。OTLP/HTTP の道は `/v1/logs`。
- ログの属性: severity は `log` の段階(Error・Warn・Info・Debug・Trace)、本文はメッセージ、target は `log` の target。instrumentation scope の名前は `opentelemetry-appender-log` の既定(空)。ファイル名・行番号は付けない(appender の `experimental_metadata_attributes` は入れない)。
- 範囲外: プラグイン(Rust の cdylib・C++・Zig)と言語の SDK(Python・Haskell)の中のログ。プラグインは自分の `log` の大域のロガー(env_logger)を持ち、ホストのロガーを通らないため。

## 10. 失敗とコスト

### 10.1 呼び出しの道筋のコスト

- 有効にしていないとき(feature 無し、または `enable: false`)の `process call` の増え方は、測ってわからない程度でなければならない。Step 1 で測り、増え方が 1% を超えたら薄い口を直す。
- 有効でサンプルしない span(`sample_ratio` で落ちた、`ec_spans: off` の EC の下)は、OTel API の非記録の span で、属性を組み立てない。属性の文字列を作るのは記録する span のときだけにする。

### 10.2 サンプル

- `sample_ratio` は根の span だけに効く。親のある span は親の印に従う(ParentBased)。ブローカーで届いた親(§7)も同じ。
- 例外は `ec_spans: overrun` の周期(§6.5)。

### 10.3 exporter の失敗

- collector につながらない・送れないときは、警告をログに出す。同じ種類の警告は 1 分に 1 回まで。
- 送れない span・ログは BatchProcessor の上限(OTel の既定、`OTEL_BSP_MAX_QUEUE_SIZE` など)で落とす。呼び出しの道筋を待たせてはならない。
- 初期化(exporter の作成)に失敗したときは、警告を出して OTel を無効のまま起動を続ける(§4.5 の値の誤りはエラー)。

## 11. テスト

| Step | 確かめること | 場所 |
| --- | --- | --- |
| 1 | feature 有り無しでビルドが通る。in-memory の span exporter で Process の span が出る(§6.2 の名前・属性・内側を作らない規則)。conf の読み方(§4、優先順位・知らないキー・誤り) | juiz_core の単体テスト |
| 2 | Connection の push・pull の親子、Topic の publish と受け手の link、スレッドをまたいでも親子が切れない(Step 2 で入れた: `telemetry::tests::otel_spans` の push・pull・Topic の publish・receive・入れ子の Topic・`TraceContext`・EC の下) | juiz_core の単体テスト |
| 3 | 2 つの System を HTTP でつなぎ、呼んだ側と呼ばれた側が 1 本のトレースになる | juiz_core の統合テスト(`tests/integration`) |
| 4 | `trace` キーの読み書き、古いヘッダ(`trace` 無し)・壊れた `traceparent`・長すぎる `tracestate`・応答の `trace` を読まないこと(Step 4 で入れた: juiz_sdk の `frame::tests::trace_key_in_the_header`、`telemetry::tests::otel_spans::frame_trace_*`)。IPC と local の伝播(統合テスト `brokers::ipc_telemetry`)。broker_suite に伝播の確かめ(feature `otel` の `telemetry::check_trace_propagation`・`remote::trace_propagates`)を足し、tcp_test_broker(feature `otel`)で回す。qmp・zenoh はそれぞれのリポジトリの CI で 1 本(juiz の rev を上げるときに足す) | juiz_sdk・juiz_core・`brokers/broker_suite`・juiz_qmp_broker・juiz_zenoh_broker |
| 5 | in-memory の metric reader で §8.2 の名前・単位・属性。EC の超過の数え方(Step 5 で入れた: `telemetry::tests::otel_spans` の `process_duration_*`・`ec_metrics_*`・`ec_holder_with_timer_ec_records_metrics`・`ec_spans_*`・`remote_call_in_overrun_cycle_is_not_sampled`・`broker_metrics_*`・`frame_size_*`・`topic_publish_and_push_failures_are_counted`)。1 kHz の EC の周期への影響はベンチマーク `bench::telemetry::bench_telemetry_ec_1khz` で測り、PR に書く | juiz_core の単体テスト |
| 6 | ログに trace_id・span_id が付く。`logs: false` で橋が付かない(Step 6 で入れた: `telemetry::tests::juiz_logger_follows_the_level_of_env_logger`、`telemetry::tests::otel_spans` の `log_in_a_process_span_has_its_trace_id_and_span_id`・`log_follows_the_level_of_env_logger`・`logs_of_opentelemetry_itself_are_not_forwarded`・`no_logs_are_forwarded_without_the_provider`・`logs_option_decides_whether_the_bridge_is_installed`) | juiz_core の単体テスト |
| 8 | Python の Process の中で opentelemetry-sdk が作った span の親が juiz の Process の span で、同じ trace_id。外の span の中から呼んでも同じトレースに続く。OTel を使っていないときは渡さない(Step 8 で入れた: 統合テスト `plugins::python::telemetry`、`telemetry::tests::otel_spans::trace_context_injects_the_current_span`)。Python に opentelemetry-sdk が無ければ統合テストは飛ばす(`scripts/test-otel.sh` は `JUIZ_TEST_OTEL_PYTHON=1` で、飛ばさず失敗にする) | juiz_core の単体テスト・統合テスト |

collector を立てたテスト(docker)は CI に入れない。Step 7 で手で確かめ、画面の写しを残した(#717 の PR)。配布物に `otel` が入っていることは wheel のスモークテストで確かめる(§3.3)。

## 12. 互換性

- 既定はどれもオフなので、今の conf・コマンド・ブローカーはそのまま動く。
- JZF1 のヘッダに `trace` を足すだけで、フレームの版(`JZF1`)・ブローカーのプラグインの ABI の版・Rust プラグインの ABI の版は変えない(§7.4)。
- `system/profile` に `option.telemetry` が出るのは足すだけ。
- 依存の `opentelemetry*` が 1.0 前なので、版上げで API が変わったら薄い口の中で吸収し、差し込む側には出さない。

## 13. Step との対応

| Step | issue | 中身 | この文書 |
| --- | --- | --- | --- |
| 0 | #710 | この仕様書 | 全部 |
| 1 | #711 | 土台: feature、薄い口、conf と `--otel`、exporter(gRPC・HTTP)、初期化と終了、測定、Process の span | §3・§4・§5・§6.1・§6.2・§10 |
| 2 | #712 | System の中の伝播: Connection、Topic、スレッドをまたぐところ | §6.3・§6.4・§7.6 |
| 3 | #713 | HTTP の伝播と 2 System の統合テスト | §6.6・§7.2 |
| 4 | #714 | JZF1 フレームの `trace`、IPC・C ABI ブローカーのホスト側、local(messenger)ブローカーの文脈 | §6.6・§7.3〜§7.6 |
| 5 | #715 | メトリクス、EC の span(`ec_spans`) | §6.5・§8 |
| 6 | #716 | ログ | §9 |
| 7 | #717 | 配布(リリース・pip に `otel`)と公式サイトの手順(docker compose で collector + Jaeger) | §3.3 |
| 8(任意) | #718 | 言語の SDK: Python の Process の中の span を juiz の span の子にする | §6.7 |

Step 1〜4 でトレースが一通りそろい、4 の後で一度区切って版を出す(Q1)。5・6 は 1 の後ならどの順でもよい。

EC の span(§6.5)は周期の数字と同じ場所を触るので Step 5 で入れる。Step 1〜4 の間は、EC から動く Process の span は `ec_spans: off` と同じく作らない。Step 5(#715)で入れた。

## 14. 対象外

- collector・Jaeger などを juiz に同梱すること(docker compose の例だけ公式サイトに置く、Step 7)。
- 管理画面(webui)にトレースを表示すること、webui のブラウザから `traceparent` を付けること。
- `log` から `tracing` への乗り換え。
- baggage の伝播。
- ROS 2 の topic・service の先への伝播、ROS 2 の中のトレース(ros2_tracing)との結合(§7.5)。
- 言語の SDK(C++・Haskell・Zig)の中や、Rust プラグインの中で作った span を juiz の span につなぐこと。要望が出てから。Python は Step 8(#718)で入れた(§6.7)。
- 引数・戻り値の中身を span やログに記録すること。
